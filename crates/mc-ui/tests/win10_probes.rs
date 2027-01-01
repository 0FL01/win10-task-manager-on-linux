/* crates/mc-ui/tests/win10_probes.rs
 *
 * Copyright 2026 Mission Center Developers
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

//! Pixel probes of the Win10 look (docs/win10-spec/probes.json): every tab is rendered offscreen
//! at the reference size (1030×705, 1 px per point) on synthetic data, then colours at probe
//! points must match exactly and text must start within ±1 px of the specified position.
//! Renders are written to `target/ui-snapshots/win10-*.png`.

use std::collections::HashMap;
use std::path::PathBuf;

use egui_kittest::{Harness, kittest::Queryable};
use image::RgbaImage;
use mc_core::config::Config;
use mc_ui::{AlwaysOnTopMode, App, AppOptions, DataSource};
use serde_json::Value;

fn spec() -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/win10-spec/probes.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn render_with(
    page: &'static str,
    suffix: &str,
    size: (f32, f32),
    extra_wait_ms: u64,
    setup: fn(&mut App),
) -> RgbaImage {
    render_keys(page, suffix, size, extra_wait_ms, setup, &[])
}

/// Like [`render_with`]; `keys` are pressed once readings have arrived.
fn render_keys(
    page: &'static str,
    suffix: &str,
    size: (f32, f32),
    extra_wait_ms: u64,
    setup: fn(&mut App),
    keys: &[egui::Key],
) -> RgbaImage {
    let mut harness = Harness::builder()
        .with_size(egui::vec2(size.0, size.1))
        .with_pixels_per_point(1.)
        .with_max_steps(400)
        .wgpu()
        .build_ui_state(
            |ui, state: &mut Option<App>| {
                if state.is_none() {
                    let ctx = ui.ctx().clone();
                    *state = Some(App::new(
                        &ctx,
                        AppOptions {
                            source: DataSource::Fixture(
                                mc_magpie::synthetic_series(20, 120),
                                HashMap::new(),
                            ),
                            config_path: None,
                            perf_overlay: false,
                            always_on_top_mode: AlwaysOnTopMode::Viewport,
                            fonts: Default::default(),
                            initial_config: Some(Config {
                                window_selected_page: page.into(),
                                ..Default::default()
                            }),
                        },
                    ));
                    setup(state.as_mut().unwrap());
                    ctx.request_repaint();
                    return;
                }
                let app = state.as_mut().unwrap();
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            None,
        );

    harness.run_steps(1);
    for _ in 0..200 {
        harness.run_steps(1);
        if harness.state().as_ref().unwrap().have_readings() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    harness.run_steps(8);
    for key in keys {
        harness.key_press(*key);
        harness.run_steps(2);
    }
    for _ in 0..extra_wait_ms / 100 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        harness.run_steps(1);
    }

    let image = harness.render().expect("offscreen wgpu render unavailable");
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&dir).unwrap();
    image
        .save(dir.join(format!("win10-{page}{suffix}.png")))
        .unwrap();
    image
}

fn hex(image: &RgbaImage, x: u32, y: u32) -> String {
    let p = image.get_pixel(x, y);
    format!("#{:02x}{:02x}{:02x}", p[0], p[1], p[2])
}

#[test]
fn fractional_rules_and_scroll_arrows_stay_contiguous() {
    use mc_ui::win10::{
        fonts, listview, metrics as m,
        paint::{self, Font},
    };

    let roles = [
        Font::Body,
        Font::BodyStrong,
        Font::Summary,
        Font::Title,
        Font::Model,
        Font::Caption,
        Font::StatValue,
        Font::DeviceName,
    ];
    for ppp in [1., 1.25, 1.5, 1.75, 2.] {
        let mut h = Harness::builder()
            .with_size(egui::vec2(360., 240.))
            .with_pixels_per_point(ppp)
            .wgpu()
            .build_ui_state(
                |ui, fonts: &mut Option<egui::FontDefinitions>| {
                    if let Some(fonts) = fonts.take() {
                        ui.ctx().set_fonts(fonts);
                        return;
                    }
                    ui.ctx().set_theme(egui::Theme::Light);
                    paint::fill(ui.painter(), 0., 0., 359., 239., egui::Color32::WHITE);
                    // Processes builds each heat-column separator one 28-point row at a time.
                    for start in [162., 190.] {
                        paint::vline(ui.painter(), 20., start, start + 27., egui::Color32::RED);
                        paint::hline(ui.painter(), start, start + 27., 20., egui::Color32::RED);
                    }
                    paint::outline(ui.painter(), 40., 40., 61., 61., egui::Color32::RED);
                    // Exercise both horizontal arrows at all four fractional pixel phases.
                    for phase in 0..4 {
                        let x = 100. + phase as f32;
                        let bottom = 90. + phase as f32 * 30.;
                        ui.push_id(phase, |ui| {
                            listview::horizontal_scrollbar(
                                ui,
                                egui::Rect::from_min_max(
                                    egui::pos2(x, bottom - 25.),
                                    egui::pos2(x + 100., bottom),
                                ),
                                &mut listview::ListState::new(&[300.]),
                            );
                        });
                    }
                    for (i, font) in roles.iter().copied().enumerate() {
                        paint::text(
                            ui.painter(),
                            260.,
                            10. + i as f32 * 28.,
                            "H",
                            font,
                            egui::Color32::BLACK,
                            egui::Align::Min,
                        );
                    }
                },
                Some(fonts::Fonts::default().definitions()),
            );
        h.run_steps(2);
        let image = h.render().expect("offscreen wgpu render unavailable");
        let snap = |v: f32| (v * ppp).round() as u32;
        for (i, font) in roles.iter().enumerate() {
            let cap_top = 10. + i as f32 * 28.;
            let (_, top, _) = ink_box(
                &image,
                &[
                    snap(250.),
                    snap(cap_top - 2.),
                    snap(330.),
                    snap(cap_top + 24.),
                ],
            )
            .expect("bundled font has visible capital ink");
            assert!(
                top.abs_diff(snap(cap_top)) <= 1,
                "{font:?} capital starts at {top}, expected {} at {ppp}x",
                snap(cap_top)
            );
        }
        let line = ppp.round().max(1.) as u32;
        for along in snap(162.)..snap(218.) {
            for across in snap(20.)..snap(20.) + line {
                assert_eq!(hex(&image, across, along), "#ff0000", "vline at {ppp}x");
                assert_eq!(hex(&image, along, across), "#ff0000", "hline at {ppp}x");
            }
        }
        let (first, end) = (snap(40.), snap(62.));
        for y in first - 1..=end {
            for x in first - 1..=end {
                let inside = x >= first && x < end && y >= first && y < end;
                let border = inside
                    && (x < first + line || x >= end - line || y < first + line || y >= end - line);
                assert_eq!(
                    hex(&image, x, y),
                    if border { "#ff0000" } else { "#ffffff" },
                    "outline ({x},{y}) at {ppp}x"
                );
            }
        }
        for phase in 0..4 {
            let phase = phase as f32;
            let cy = (90. + phase * 30. - m::SCROLLBAR_W / 2.).round();
            let y = ((cy + 0.5) * ppp).floor() as u32;
            let left = (100. + phase + m::SCROLL_ARROW_H / 2.).round();
            let right = (200. + phase - m::SCROLLBAR_W - m::SCROLL_ARROW_H / 2.).round();
            for (first, last) in [(left - 2., left + 1.), (right - 1., right + 2.)] {
                let first = ((first + 0.5) * ppp).floor() as u32;
                let last = ((last + 0.5) * ppp).floor() as u32;
                for x in first..=last {
                    assert_eq!(hex(&image, x, y), "#000000", "scroll arrow at {ppp}x");
                }
            }
        }
    }
}

/// Left, top and right edge of dark ink (luminance < 170) inside `[x0, y0, x1, y1]`.
fn ink_box(image: &RgbaImage, region: &[u32]) -> Option<(u32, u32, u32)> {
    let (mut min_x, mut min_y, mut max_x) = (u32::MAX, u32::MAX, 0);
    for y in region[1]..=region[3] {
        for x in region[0]..=region[2] {
            let p = image.get_pixel(x, y);
            let lum = (p[0] as u32 + p[1] as u32 + p[2] as u32) / 3;
            if lum < 170 {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
            }
        }
    }
    (min_x != u32::MAX).then_some((min_x, min_y, max_x))
}

/// Checks the probes of `groups`; `frame_only` restricts colour probes to the window frame.
fn check(page: &'static str, groups: &[&str], frame_only: bool) {
    let spec = spec();
    // Frozen probes were measured with four resource columns. Exercise the new
    // default GPU layout separately rather than changing historical pixel evidence.
    let image = render_with(page, "", (1030., 705.), 0, |app| {
        app.configure_for_test(|config| {
            config.apps_page_visible_columns = "cpu;memory;drive;network".into()
        });
    });
    let mut failures = vec![];
    for group in groups {
        for probe in spec["probes"][group].as_array().unwrap() {
            if frame_only && probe.get("frame").is_none() {
                continue;
            }
            let (x, y) = (
                probe["x"].as_u64().unwrap() as u32,
                probe["y"].as_u64().unwrap() as u32,
            );
            let expected = probe["color"].as_str().unwrap();
            let actual = hex(&image, x, y);
            if actual != expected {
                failures.push(format!(
                    "{group} ({x},{y}) {}: expected {expected}, got {actual}",
                    probe["what"].as_str().unwrap()
                ));
            }
        }
        for text in spec["text"][group].as_array().unwrap() {
            let region: Vec<u32> = text["region"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_u64().unwrap() as u32)
                .collect();
            let (ex, ey) = (
                text["x"].as_u64().unwrap() as i64,
                text["y"].as_u64().unwrap() as i64,
            );
            // Right-aligned text with fixture-dependent content: compare the right edge instead
            let right = text.get("right").and_then(Value::as_u64).map(|r| r as i64);
            match ink_box(&image, &region) {
                Some((x, y, max_x))
                    if (right.map_or(x as i64 - ex, |r| max_x as i64 - r)).abs() <= 1
                        && (y as i64 - ey).abs() <= 1 => {}
                found => failures.push(format!(
                    "{group} text {}: expected ink at ({ex},{ey}) ±1, found {found:?}",
                    text["what"].as_str().unwrap()
                )),
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} probe(s) failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn frame_processes() {
    check("apps-page", &["common", "processes"], true);
}

#[test]
fn frame_performance() {
    check("performance-page", &["common", "performance"], true);
}

#[test]
fn frame_details() {
    check("details-page", &["common", "details"], true);
}

#[test]
fn frame_services() {
    check("services-page", &["common", "services"], true);
}

#[test]
fn page_processes() {
    check("apps-page", &["common", "processes"], false);
}

#[test]
fn compact_fewer_details() {
    let image = render_with("apps-page", "-compact", (400., 380.), 0, |app| {
        app.set_fewer_details_for_test(true)
    });
    // Footer line 50 px above the bottom, no tab strip, disabled End task button
    assert_eq!(hex(&image, 200, 330), "#a0a0a0");
    assert_eq!(
        hex(&image, 200, 76),
        "#ffffff",
        "no tab strip line in compact mode"
    );
    assert_eq!(hex(&image, 309, 354), "#bfbfbf", "End task border");
    assert!(
        ink_box(&image, &[30, 32, 200, 60]).is_some(),
        "first app name"
    );
}

#[test]
fn page_performance() {
    check("performance-page", &["common", "performance"], false);
}

/// Visual check with several readings of history (not a probe): writes
/// `target/ui-snapshots/win10-performance-page-history.png`.
#[test]
#[ignore]
fn performance_history_snapshot() {
    render_with("performance-page", "-history", (1030., 705.), 6000, |_| {});
}

/// Visual check of every performance device page (not a probe).
#[test]
#[ignore]
fn performance_device_snapshots() {
    use egui::Key;
    for (n, key) in [Key::F2, Key::F3, Key::F4, Key::F5, Key::F6, Key::F7]
        .into_iter()
        .enumerate()
    {
        render_keys(
            "performance-page",
            &format!("-device{}", n + 2),
            (1030., 705.),
            3000,
            |_| {},
            &[key],
        );
    }
}

#[test]
fn page_details() {
    check("details-page", &["common", "details"], false);
}

#[test]
fn page_services() {
    check("services-page", &["common", "services"], false);
}

/// The device list separator of the Performance tab can be dragged wider; the width is saved.
#[test]
fn performance_list_separator_drags() {
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1030., 705.))
        .with_pixels_per_point(1.)
        .with_max_steps(400)
        .wgpu()
        .build_ui_state(
            |ui, state: &mut Option<App>| {
                if state.is_none() {
                    let ctx = ui.ctx().clone();
                    *state = Some(App::new(
                        &ctx,
                        AppOptions {
                            source: DataSource::Fixture(
                                mc_magpie::synthetic_series(20, 120),
                                HashMap::new(),
                            ),
                            config_path: None,
                            perf_overlay: false,
                            always_on_top_mode: AlwaysOnTopMode::Viewport,
                            fonts: Default::default(),
                            initial_config: Some(Config {
                                window_selected_page: "performance-page".into(),
                                ..Default::default()
                            }),
                        },
                    ));
                    ctx.request_repaint();
                    return;
                }
                let app = state.as_mut().unwrap();
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            None,
        );
    harness.run_steps(1);
    for _ in 0..200 {
        harness.run_steps(1);
        if harness.state().as_ref().unwrap().have_readings() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    harness.run_steps(4);

    let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let start = egui::pos2(212., 400.);
    harness.event(egui::Event::PointerMoved(start));
    harness.run_steps(1);
    harness.event(press(start, true));
    harness.run_steps(1);
    for x in [230., 260., 300., 330.] {
        harness.event(egui::Event::PointerMoved(egui::pos2(x, 400.)));
        harness.run_steps(1);
    }
    harness.event(press(egui::pos2(330., 400.), false));
    harness.run_steps(1);
    harness.event(egui::Event::PointerMoved(egui::pos2(700., 600.)));
    harness.run_steps(3);

    // The list starts after the 1 px window border: separator at x 330 = width 329
    let width = harness
        .state()
        .as_ref()
        .unwrap()
        .config()
        .performance_sidebar_width;
    assert_eq!(width, 329);
    let image = harness.render().expect("offscreen wgpu render unavailable");
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    image
        .save(dir.join("win10-performance-wide-list.png"))
        .unwrap();
    assert_eq!(hex(&image, 330, 600), "#d9d9d9", "separator moved to x 330");
    assert_eq!(
        hex(&image, 212, 600),
        "#ffffff",
        "old separator position is free"
    );
    // Page geometry follows: graph grid starts at 241 + (330 − 212)
    assert_eq!(
        hex(&image, 241 + 118, 230),
        "#117dbb",
        "graph left border shifted"
    );
}

/// The Network header keeps sorting while it shows a tooltip.
#[test]
fn network_header_click_sorts() {
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1030., 705.))
        .with_pixels_per_point(1.)
        .wgpu()
        .build_ui_state(
            |ui, state: &mut Option<App>| {
                if state.is_none() {
                    let ctx = ui.ctx().clone();
                    *state = Some(App::new(
                        &ctx,
                        AppOptions {
                            source: DataSource::Fixture(
                                mc_magpie::synthetic_series(5, 50),
                                HashMap::new(),
                            ),
                            config_path: None,
                            perf_overlay: false,
                            always_on_top_mode: AlwaysOnTopMode::Viewport,
                            fonts: Default::default(),
                            initial_config: Some(Config {
                                window_selected_page: "apps-page".into(),
                                ..Default::default()
                            }),
                        },
                    ));
                    return;
                }
                let app = state.as_mut().unwrap();
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            None,
        );
    for _ in 0..50 {
        harness.run_steps(1);
        if harness.state().as_ref().unwrap().have_readings() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let at = egui::pos2(490., 110.);
    harness.event(egui::Event::PointerMoved(at));
    harness.run_steps(1);
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(1);
    }
    harness.run_steps(2);
    assert_eq!(
        harness
            .state()
            .as_ref()
            .unwrap()
            .config()
            .apps_page_sorting_column_name,
        "network"
    );
}

fn app_harness(config_path: PathBuf) -> Harness<'static, Option<App>> {
    Harness::builder()
        .with_size(egui::vec2(1030., 705.))
        .with_pixels_per_point(1.)
        // Real frame pacing, so two clicks fall within the double-click window
        .with_step_dt(1. / 60.)
        .wgpu()
        .build_ui_state(
            move |ui, state: &mut Option<App>| {
                if state.is_none() {
                    let ctx = ui.ctx().clone();
                    *state = Some(App::new(
                        &ctx,
                        AppOptions {
                            source: DataSource::Fixture(
                                mc_magpie::synthetic_series(5, 50),
                                HashMap::new(),
                            ),
                            config_path: Some(config_path.clone()),
                            perf_overlay: false,
                            always_on_top_mode: AlwaysOnTopMode::Viewport,
                            fonts: Default::default(),
                            initial_config: None,
                        },
                    ));
                    return;
                }
                let app = state.as_mut().unwrap();
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            None,
        )
}

/// Performance acceptance uses one repeating sample: tooltip time must not change its bytes.
fn performance_harness(
    config: Config,
    reading: mc_magpie::Readings,
    pixels_per_point: f32,
) -> Harness<'static, Option<App>> {
    page_harness("performance-page", config, reading, pixels_per_point)
}

/// The dialog that `event` of the backend opens in a window of `size`, saved for looking at.
fn event_dialog(
    event: mc_magpie::Event,
    size: (i32, i32),
    name: &str,
) -> Harness<'static, Option<App>> {
    let config = Config {
        window_width: size.0,
        window_height: size.1,
        ..Default::default()
    };
    let mut harness = performance_harness(config, mc_magpie::synthetic_readings(1, 20), 1.);
    let app = harness.state_mut().as_mut().unwrap();
    app.handle_event_for_test(event);
    harness.run_steps(8);
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&out).unwrap();
    let clash = harness.output().shapes.iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Text(shown) if shown.galley.job.text.contains(" use of "))
    });
    assert!(!clash, "{name}: two widgets with one id");
    let image = harness.render().unwrap();
    image.save(out.join(format!("win10-{name}.png"))).unwrap();
    harness
}

/// Whether `text` is drawn and not cut off.
fn drawn(harness: &Harness<'_, Option<App>>, text: &str) -> bool {
    harness.output().shapes.iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Text(shown) if shown.galley.job.text == text
            && shape.clip_rect.contains_rect(shown.visual_bounding_rect()))
    })
}

#[test]
fn successful_eject_opens_no_dialog() {
    let event = mc_magpie::Event::EjectResult {
        disk_id: "disk".into(),
        result: Ok(()),
    };
    let harness = event_dialog(event, (1030, 705), "eject-done");
    assert!(drawn(&harness, "Performance") && !drawn(&harness, "Failed To Eject"));
}

/// A fixed repeating fixture for offscreen interaction tests in any tab.
fn page_harness(
    page: &str,
    config: Config,
    reading: mc_magpie::Readings,
    pixels_per_point: f32,
) -> Harness<'static, Option<App>> {
    let config = Config {
        window_selected_page: page.into(),
        ..config
    };
    let mut harness = Harness::builder()
        .with_size(egui::vec2(
            config.window_width as f32,
            config.window_height as f32,
        ))
        .with_pixels_per_point(pixels_per_point)
        .with_step_dt(1. / 60.)
        .with_max_steps(400)
        .wgpu()
        .build_ui_state(
            move |ui, state: &mut Option<App>| {
                if state.is_none() {
                    let ctx = ui.ctx().clone();
                    *state = Some(App::new(
                        &ctx,
                        AppOptions {
                            source: DataSource::Fixture(vec![reading.clone()], HashMap::new()),
                            config_path: None,
                            perf_overlay: false,
                            always_on_top_mode: AlwaysOnTopMode::Viewport,
                            fonts: Default::default(),
                            initial_config: Some(config.clone()),
                        },
                    ));
                    ctx.request_repaint();
                    return;
                }
                let app = state.as_mut().unwrap();
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            None,
        );
    wait_ready(&mut harness);
    assert!(
        harness.state().as_ref().unwrap().have_readings(),
        "fixed {page} fixture did not arrive within the bounded wait"
    );
    harness
}

#[test]
fn about_credits_are_visible_at_default_and_minimum_sizes() {
    for (width, height) in [(1030, 705), (760, 540)] {
        let config = Config {
            window_width: width,
            window_height: height,
            ..Default::default()
        };
        let mut h = page_harness("apps-page", config, mc_magpie::synthetic_readings(0, 1), 1.);
        h.state_mut()
            .as_mut()
            .unwrap()
            .open_dialog_for_test(Some(mc_ui::cx::Dialog::About));
        h.run_steps(8);
        let viewport =
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width as f32, height as f32));
        for label in ["imakiri · #19, #21, #23, #25", "Mission Center Developers"] {
            let rect = h.get_by_label_contains(label).rect();
            assert!(
                viewport.contains_rect(rect),
                "{label} credit is clipped: {rect:?}"
            );
        }
    }
}

fn wait_ready(harness: &mut Harness<'static, Option<App>>) {
    for _ in 0..100 {
        harness.run_steps(1);
        if harness.state().as_ref().is_some_and(|a| a.have_readings()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    harness.run_steps(3);
}

fn button(harness: &mut Harness<'static, Option<App>>, pos: egui::Pos2, pressed: bool) {
    harness.event(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run_steps(1);
}

fn drag(harness: &mut Harness<'static, Option<App>>, from: egui::Pos2, to: egui::Pos2) {
    harness.event(egui::Event::PointerMoved(from));
    harness.run_steps(1);
    button(harness, from, true);
    for k in 1..=6 {
        let t = k as f32 / 6.;
        harness.event(egui::Event::PointerMoved(from + (to - from) * t));
        harness.run_steps(1);
    }
    button(harness, to, false);
}

fn click(harness: &mut Harness<'static, Option<App>>, pos: egui::Pos2) {
    harness.event(egui::Event::PointerMoved(pos));
    harness.run_steps(1);
    button(harness, pos, true);
    button(harness, pos, false);
}

#[test]
fn dark_theme_and_system_page_render_without_changing_light_geometry() {
    let dark = render_with("performance-page", "dark-cpu", (1030., 705.), 0, |app| {
        app.configure_for_test(|config| config.theme = mc_core::config::Theme::Dark);
    });
    assert_eq!(&dark.get_pixel(900, 40).0[..3], &[32, 32, 32]);
    let system = render_with("performance-page", "dark-system", (760., 540.), 0, |app| {
        app.configure_for_test(|config| {
            config.theme = mc_core::config::Theme::Dark;
            config.performance_selected_page = "system".into();
        });
    });
    assert_eq!(&system.get_pixel(730, 100).0[..3], &[32, 32, 32]);
    let processes = render_with("apps-page", "dark-processes", (1030., 705.), 0, |app| {
        app.configure_for_test(|config| config.theme = mc_core::config::Theme::Dark);
    });
    assert_eq!(&processes.get_pixel(900, 40).0[..3], &[32, 32, 32]);
}

fn bright_ink_count(image: &RgbaImage, region: [u32; 4]) -> usize {
    (region[1]..=region[3])
        .flat_map(|y| (region[0]..=region[2]).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            image.get_pixel(x, y).0[..3]
                .iter()
                .all(|value| *value >= 200)
        })
        .count()
}

#[test]
fn dark_close_glyph_and_menu_text_keep_foreground_ink() {
    let mut h = performance_harness(
        Config {
            theme: mc_core::config::Theme::Dark,
            ..Default::default()
        },
        mc_magpie::synthetic_readings(0, 1),
        1.,
    );
    h.state_mut()
        .as_mut()
        .unwrap()
        .configure_for_test(|config| config.app_update_paused = true);
    h.remove_cursor();
    h.run_steps(2);
    let normal = h.render().unwrap();
    assert_eq!(hex(&normal, 985, 3), "#202020");
    assert!(
        bright_ink_count(&normal, [1003, 11, 1012, 20]) >= 8,
        "normal close X"
    );
    assert!(
        bright_ink_count(&normal, [9, 10, 100, 23]) >= 12,
        "title text"
    );
    assert!(
        bright_ink_count(&normal, [238, 103, 335, 123]) >= 12,
        "page text"
    );

    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&out).unwrap();
    normal
        .save(out.join("win10-dark-caption-normal.png"))
        .unwrap();
    let close = egui::pos2(1007., 16.);
    h.hover_at(close);
    h.run_steps(2);
    let hover = h.render().unwrap();
    assert_eq!(hex(&hover, 985, 3), "#e81123");
    assert!(
        bright_ink_count(&hover, [1003, 11, 1012, 20]) >= 8,
        "white hover X on red"
    );
    hover
        .save(out.join("win10-dark-caption-hover.png"))
        .unwrap();
    button(&mut h, close, true);
    let pressed = h.render().unwrap();
    assert_eq!(hex(&pressed, 985, 3), "#f1707a");
    assert!(
        bright_ink_count(&pressed, [1003, 11, 1012, 20]) >= 8,
        "white pressed X on red"
    );
    pressed
        .save(out.join("win10-dark-caption-pressed.png"))
        .unwrap();

    // Release outside the close button, then inspect actual hovered drop-down text.
    let view = egui::pos2(110., 40.);
    h.hover_at(view);
    button(&mut h, view, false);
    click(&mut h, view);
    h.run_steps(3);
    let theme_text = h
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == "Theme" => {
                Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
            }
            _ => None,
        })
        .expect("View menu renders the Theme item");
    h.hover_at(theme_text.center());
    h.run_steps(3);
    let light_text = h
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == "Light" => {
                Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
            }
            _ => None,
        })
        .expect("Theme submenu renders the Light item");
    h.hover_at(light_text.center());
    h.run_steps(3);
    let menu = h.render().unwrap();
    assert_eq!(
        hex(
            &menu,
            (theme_text.left() - 5.) as u32,
            theme_text.center().y as u32
        ),
        "#325b78",
        "hovered menu surface"
    );
    assert!(
        bright_ink_count(
            &menu,
            [
                theme_text.left() as u32,
                theme_text.top() as u32,
                theme_text.right().ceil() as u32,
                theme_text.bottom().ceil() as u32,
            ]
        ) >= 8,
        "foreground menu ink on the hover surface"
    );
    menu.save(out.join("win10-dark-menu-foreground.png"))
        .unwrap();
}

#[test]
fn graph_colors_follow_explicit_and_system_theme_without_new_samples() {
    let mut h = performance_harness(
        Config {
            performance_page_cpu_graph: 1,
            performance_page_cpu_graph_bottom: 0,
            ..Default::default()
        },
        mc_magpie::synthetic_readings(0, 1),
        1.,
    );
    h.state_mut()
        .as_mut()
        .unwrap()
        .configure_for_test(|config| config.app_update_paused = true);
    h.run_steps(2);
    let applied = h.state().as_ref().unwrap().stats.readings_applied;
    assert!(applied > 0);
    let light = h.render().unwrap();
    assert_eq!(hex(&light, 241, 200), "#117dbb", "1 px graph border");
    assert_eq!(hex(&light, 300, 160), "#ffffff", "graph background");
    assert_eq!(hex(&light, 300, 183), "#d9eaf4", "cached graph grid");
    let fill = (152..465)
        .find_map(|y| {
            (242..1004)
                .find(|&x| hex(&light, x, y) == "#f1f6fa")
                .map(|x| (x, y))
        })
        .expect("the initial sample has a visible CPU-hue fill");
    let graph = |image: &RgbaImage| image::imageops::crop_imm(image, 241, 151, 764, 315).to_image();

    h.state_mut()
        .as_mut()
        .unwrap()
        .configure_for_test(|config| {
            config.theme = mc_core::config::Theme::Dark;
        });
    h.run_steps(2);
    let dark = h.render().unwrap();
    assert_eq!(hex(&dark, 241, 200), "#4d9ecc", "dark graph border");
    assert_eq!(hex(&dark, 300, 160), "#202020", "dark graph background");
    assert_eq!(hex(&dark, 300, 183), "#1c3c4f", "cached grid recolored");
    assert_eq!(
        hex(&dark, fill.0, fill.1),
        "#1e2b33",
        "cached fill recolored"
    );
    assert_eq!(h.state().as_ref().unwrap().stats.readings_applied, applied);

    h.state_mut()
        .as_mut()
        .unwrap()
        .configure_for_test(|config| {
            config.theme = mc_core::config::Theme::System;
        });
    for (theme, expected) in [
        (egui::Theme::Light, &light),
        (egui::Theme::Dark, &dark),
        (egui::Theme::Light, &light),
    ] {
        h.input_mut().system_theme = Some(theme);
        h.run_steps(2);
        let actual = h.render().unwrap();
        assert_eq!(
            graph(&actual),
            graph(expected),
            "System {theme:?} updates every graph pixel without altering geometry/history"
        );
        assert_eq!(h.state().as_ref().unwrap().stats.readings_applied, applied);
    }
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&out).unwrap();
    light.save(out.join("win10-theme-graph-light.png")).unwrap();
    dark.save(out.join("win10-theme-graph-dark.png")).unwrap();
}

#[test]
fn system_metadata_copies_full_values_and_system_theme_follows_desktop() {
    let mut reading = mc_magpie::synthetic_series(1, 1).remove(0);
    reading.cpu.name = Some(format!(
        "Synthetic CPU {}",
        "full metadata value ".repeat(12)
    ));
    let expected = reading.cpu.name.as_ref().unwrap().trim().to_owned();
    let mut h = performance_harness(
        Config {
            performance_selected_page: "system".into(),
            theme: mc_core::config::Theme::System,
            window_width: 760,
            window_height: 540,
            ..Default::default()
        },
        reading,
        1.,
    );
    assert_eq!(
        h.state()
            .as_ref()
            .unwrap()
            .config()
            .performance_selected_page,
        "system"
    );
    let metadata = h
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text)
                if text.pos.x > 230. && text.galley.job.text.starts_with("Synthetic CPU") =>
            {
                assert!(
                    text.galley.job.text.ends_with('…'),
                    "long metadata is elided on screen"
                );
                Some(text.pos)
            }
            _ => None,
        })
        .expect("System renders the CPU model as a metadata row");
    let pos = metadata + egui::vec2(8., 5.);
    h.event(egui::Event::PointerMoved(pos));
    h.run_steps(1);
    button(&mut h, pos, true);
    button(&mut h, pos, false);
    assert!(
        h.output().platform_output.commands.iter().any(|command| {
            matches!(command, egui::OutputCommand::CopyText(value) if value == &expected)
        }),
        "clipboard at {pos:?}: {:?}",
        h.output().platform_output.commands
    );
    h.input_mut().system_theme = Some(egui::Theme::Dark);
    h.run_steps(2);
    let dark = h.render().unwrap();
    assert_eq!(hex(&dark, 730, 100), "#202020");
    h.input_mut().system_theme = Some(egui::Theme::Light);
    h.run_steps(2);
    let light = h.render().unwrap();
    assert_eq!(hex(&light, 730, 100), "#ffffff");
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    light.save(dir.join("win10-system-light.png")).unwrap();
}

/// Original battery design, not historical Win10 pixel measurements.
#[test]
fn performance_batteries_cards_theme_and_dpi() {
    use mc_magpie::magpie_types::battery::Battery;
    let mut reading = mc_magpie::synthetic_readings(0, 1);
    reading.batteries[0].vendor = None;
    reading.batteries[0].model = Some("Laptop".into());
    reading.batteries.extend([
        Battery {
            name: "01-mouse".into(),
            model: Some("MX Master 3S".into()),
            kind: Some(5),
            power_supply: Some(false),
            percentage: 0.5,
            state: Some(2),
            ..Default::default()
        },
        Battery {
            name: "02-headphones".into(),
            model: Some("Headphones".into()),
            kind: Some(19),
            power_supply: Some(false),
            percentage: 0.7,
            state: Some(2),
            ..Default::default()
        },
    ]);
    let config = Config {
        performance_selected_page: "battery".into(),
        performance_sidebar_order: "battery;cpu;memory;system".into(),
        app_update_interval: 2,
        ..Default::default()
    };
    let mut h = performance_harness(config.clone(), reading.clone(), 1.);
    for _ in 0..100 {
        h.run_steps(1);
        if h.state().as_ref().unwrap().stats.readings_applied >= 3 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(h.state().as_ref().unwrap().stats.readings_applied >= 3);
    h.state_mut()
        .as_mut()
        .unwrap()
        .configure_for_test(|c| c.app_update_paused = true);
    h.run_steps(2);
    let applied = h.state().as_ref().unwrap().stats.readings_applied;
    let cards = ["Laptop —", "MX Master 3S —", "Headphones —"]
        .map(|name| h.get_by_label_contains(name).rect());
    assert!(
        cards
            .iter()
            .all(|card| card.width() >= 224. && card.height() == 104.)
    );
    assert!(cards.iter().all(|card| card.top() == cards[0].top()));
    assert!(
        cards
            .windows(2)
            .all(|pair| pair[0].right() + 12. <= pair[1].left())
    );
    assert_eq!(
        h.output()
            .shapes
            .iter()
            .filter(|s| matches!(&s.shape,
        egui::Shape::Text(t) if t.galley.job.text == "Batteries"))
            .count(),
        2,
        "one sidebar row plus the page title"
    );
    let light = h.render().unwrap();
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&out).unwrap();
    light
        .save(out.join("win10-performance-batteries-light.png"))
        .unwrap();
    assert_eq!(
        hex(&light, 25, 111),
        "#707070",
        "neutral connected sidebar contour"
    );
    assert_eq!(
        hex(&light, 26, 112),
        "#d9d9d9",
        "empty icon, not a charge indicator"
    );
    let graph = |image: &RgbaImage| image::imageops::crop_imm(image, 242, 152, 761, 285).to_image();
    for (index, pair) in mc_ui::win10::palette::BATTERY_SERIES
        .iter()
        .take(3)
        .enumerate()
    {
        let color = pair[0];
        assert_eq!(
            light
                .get_pixel(
                    cards[index].left() as u32 + 14,
                    cards[index].top() as u32 + 82
                )
                .0[..3],
            color.to_array()[..3]
        );
        assert!(
            h.output()
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::Shape::Path(path)
                if matches!(path.stroke.color, egui::epaint::ColorMode::Solid(ink) if ink == color)
                    && path.points.iter().any(|p| p.x > 241. && p.y > 151. && p.y < 437.))),
            "{color:?} is an independent charge line, not only its card legend"
        );
    }
    h.state_mut()
        .as_mut()
        .unwrap()
        .configure_for_test(|c| c.theme = mc_core::config::Theme::Dark);
    h.run_steps(2);
    let dark = h.render().unwrap();
    dark.save(out.join("win10-performance-batteries-dark.png"))
        .unwrap();
    assert_eq!(hex(&dark, 25, 111), "#aaaaaa");
    for (index, pair) in mc_ui::win10::palette::BATTERY_SERIES
        .iter()
        .take(3)
        .enumerate()
    {
        let color = pair[1];
        assert_eq!(
            dark.get_pixel(
                cards[index].left() as u32 + 14,
                cards[index].top() as u32 + 82
            )
            .0[..3],
            color.to_array()[..3]
        );
        assert!(
            h.output()
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::Shape::Path(path)
                if matches!(path.stroke.color, egui::epaint::ColorMode::Solid(ink) if ink == color)
                    && path.points.iter().any(|p| p.x > 241. && p.y > 151. && p.y < 437.)))
        );
    }
    h.state_mut()
        .as_mut()
        .unwrap()
        .configure_for_test(|c| c.theme = mc_core::config::Theme::System);
    for (theme, expected) in [(egui::Theme::Light, &light), (egui::Theme::Dark, &dark)] {
        h.input_mut().system_theme = Some(theme);
        h.run_steps(2);
        assert_eq!(
            graph(&h.render().unwrap()),
            graph(expected),
            "theme repaint preserves samples"
        );
        assert_eq!(h.state().as_ref().unwrap().stats.readings_applied, applied);
    }
    drop(h);
    let mut high = performance_harness(config, reading, 2.);
    let image = high.render().unwrap();
    assert_eq!(
        high.get_by_label_contains("Laptop —").rect(),
        cards[0],
        "same logical card geometry at 2×"
    );
    assert_eq!(hex(&image, 50, 222), "#707070");
    assert_eq!(
        hex(&image, 51, 222),
        "#707070",
        "one logical-pixel contour scales to two physical pixels"
    );
    image
        .save(out.join("win10-performance-batteries-2x.png"))
        .unwrap();
}

#[test]
fn performance_batteries_controls_and_minimum_overflow() {
    use egui_kittest::kittest::NodeT;
    use mc_magpie::magpie_types::battery::Battery;
    let mut reading = mc_magpie::synthetic_readings(0, 1);
    reading.batteries[0].vendor = None;
    reading.batteries[0].model = Some("Laptop".into());
    reading.batteries.extend([
        Battery {
            name: "01-mouse".into(),
            model: Some("MX Master 3S".into()),
            kind: Some(5),
            power_supply: Some(false),
            percentage: 0.5,
            state: Some(2),
            ..Default::default()
        },
        Battery {
            name: "02-headphones".into(),
            model: Some("Headphones".into()),
            kind: Some(19),
            power_supply: Some(false),
            percentage: 0.7,
            state: Some(2),
            ..Default::default()
        },
    ]);
    let config = Config {
        performance_selected_page: "battery".into(),
        performance_sidebar_order: "battery;cpu;memory;system".into(),
        ..Default::default()
    };
    let mut h = performance_harness(config.clone(), reading.clone(), 1.);
    h.state_mut()
        .as_mut()
        .unwrap()
        .configure_for_test(|c| c.app_update_paused = true);
    h.run_steps(2);
    let mouse = h.get_by_label_contains("MX Master 3S —").rect().center();
    click(&mut h, mouse);
    h.run_steps(2);
    assert_eq!(
        h.get_by_label_contains("MX Master 3S —")
            .accesskit_node()
            .data()
            .is_expanded(),
        Some(true)
    );
    click(&mut h, mouse);
    assert!(h.ctx.input(|i| {
        i.pointer
            .button_double_clicked(egui::PointerButton::Primary)
    }));
    h.run_steps(2);
    assert_eq!(
        h.get_by_label_contains("MX Master 3S —")
            .accesskit_node()
            .data()
            .is_expanded(),
        Some(false)
    );
    assert_eq!(
        h.ctx.content_rect().size(),
        egui::vec2(1030., 705.),
        "card double click never enters summary"
    );
    h.get_by_label_contains("MX Master 3S —").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Space);
    h.run_steps(2);
    assert_eq!(
        h.get_by_label_contains("MX Master 3S —")
            .accesskit_node()
            .data()
            .is_expanded(),
        Some(true)
    );
    h.get_by_label_contains("Headphones —").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert_eq!(
        h.get_by_label_contains("MX Master 3S —")
            .accesskit_node()
            .data()
            .is_expanded(),
        Some(false)
    );
    assert_eq!(
        h.get_by_label_contains("Headphones —")
            .accesskit_node()
            .data()
            .is_expanded(),
        Some(true)
    );
    // Inspect the key-down frame; Harness::key_press also runs key-up, clearing transient output.
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::COMMAND));
    h.event(egui::Event::Key {
        key: egui::Key::C,
        pressed: true,
        modifiers: egui::Modifiers::COMMAND,
        repeat: false,
        physical_key: None,
    });
    h.run_steps(1);
    let commands = &h.output().platform_output.commands;
    assert!(commands.iter().any(|cmd| matches!(cmd,
        egui::OutputCommand::CopyText(value) if value.contains("Laptop") && value.contains("MX Master 3S")
            && value.contains("Headphones") && value.contains("Powering System:        Yes"))), "{commands:?}");
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    h.key_up(egui::Key::C);
    h.run_steps(1);
    h.event(egui::Event::PointerMoved(mouse));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos: mouse,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(1);
    }
    h.run_steps(2);
    assert_eq!(
        h.get_by_label_contains("Headphones —")
            .accesskit_node()
            .data()
            .is_expanded(),
        Some(true)
    );
    let copy = h
        .output()
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.job.text == "Copy" => Some(t.pos + egui::vec2(5., 5.)),
            _ => None,
        })
        .expect("card right click opens the group menu");
    click(&mut h, copy);
    assert!(h.output().platform_output.commands.iter().any(|cmd| matches!(cmd,
        egui::OutputCommand::CopyText(value) if value.contains("Laptop") && value.contains("MX Master 3S")
            && value.contains("Headphones"))));
    let graph = egui::pos2(600., 250.);
    // End the earlier menu-click sequence: egui distinguishes double from triple clicks.
    h.run_steps(40);
    click(&mut h, graph);
    click(&mut h, graph);
    h.run_steps(4);
    assert_eq!(h.ctx.content_rect().size(), egui::vec2(400., 380.));
    assert!(
        h.query_by_label_contains("Headphones —").is_none(),
        "summary contains only the shared graph"
    );
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::M);
    h.run_steps(4);
    assert_eq!(h.ctx.content_rect().size(), egui::vec2(1030., 705.));
    drop(h);

    let long_name = format!("Long device {}", "extended model ".repeat(12));
    for index in 0..5 {
        reading.batteries.push(Battery {
            name: format!("03-keyboard-{index}"),
            model: Some(if index == 0 {
                long_name.clone()
            } else {
                format!("Keyboard {index}")
            }),
            kind: Some(6),
            power_supply: Some(false),
            percentage: 0.6,
            ..Default::default()
        });
    }
    let mut h = performance_harness(
        Config {
            window_width: 760,
            window_height: 540,
            ..config
        },
        reading,
        1.,
    );
    h.state_mut()
        .as_mut()
        .unwrap()
        .configure_for_test(|c| c.app_update_paused = true);
    h.run_steps(2);
    let laptop = h.get_by_label_contains("Laptop —").rect();
    let mouse = h.get_by_label_contains("MX Master 3S —").rect();
    let headphones = h.get_by_label_contains("Headphones —").rect();
    assert_eq!(laptop.top(), mouse.top());
    assert!(
        headphones.top() > mouse.top(),
        "minimum width wraps into two columns"
    );
    h.get_by_label_contains("Long device").focus();
    h.run_steps(3);
    assert!(h.get_by_label_contains("Long device").is_focused());
    assert!(
        h.output()
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, egui::Shape::Text(t)
        if t.galley.job.text.starts_with("Long device") && t.galley.job.text.ends_with('…')
            && s.clip_rect.contains(t.pos) && s.clip_rect.contains(t.pos + t.galley.size())))
    );
    h.get_by_label_contains("Keyboard 4 —").focus();
    h.run_steps(3);
    let last = h.get_by_label_contains("Keyboard 4 —").rect();
    assert!(
        last.top() >= 77. && last.bottom() <= 490.,
        "keyboard focus reveals overflowed cards: {last:?}"
    );
    h.key_press(egui::Key::Space);
    h.run_steps(3);
    assert_eq!(
        h.get_by_label_contains("Keyboard 4 —")
            .accesskit_node()
            .data()
            .is_expanded(),
        Some(true)
    );
    h.hover_at(egui::pos2(600., 400.));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0., -10_000.),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(4);
    let value_pos = h
        .output()
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t)
                if t.galley.job.text == "Keyboard" && s.clip_rect.contains(t.pos) =>
            {
                Some(t.pos)
            }
            _ => None,
        })
        .expect("selected device metadata remains reachable below all card rows");
    click(&mut h, value_pos + egui::vec2(4., 4.));
    assert!(
        h.output()
            .platform_output
            .commands
            .iter()
            .any(|cmd| matches!(cmd,
        egui::OutputCommand::CopyText(value) if value == "Keyboard"))
    );
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&out).unwrap();
    h.render()
        .unwrap()
        .save(out.join("win10-performance-batteries-minimum-details.png"))
        .unwrap();
    // Widening the sidebar recomputes the same bounded grid instead of imposing three columns.
    h.set_size(egui::vec2(1030., 705.));
    h.run_steps(3);
    drag(&mut h, egui::pos2(212., 300.), egui::pos2(450., 300.));
    h.run_steps(3);
    assert!(h.get_by_label_contains("Laptop —").rect().width() >= 224.);
}

/// Column widths, column order, sorting and collapsed groups survive closing and reopening.
#[test]
fn ui_state_survives_restart() {
    let dir = std::env::temp_dir().join(format!("mc-persist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    let first_config = mc_core::config::Config {
        window_selected_page: "apps-page".into(),
        ..Default::default()
    };
    first_config.save(&path).unwrap();

    {
        let mut h = app_harness(path.clone());
        wait_ready(&mut h);
        // Widen CPU: its separator 308 → 340
        drag(&mut h, egui::pos2(308., 110.), egui::pos2(340., 110.));
        // Network header (now 487–558) dropped onto Memory (341–412)
        drag(&mut h, egui::pos2(520., 110.), egui::pos2(370., 110.));
        // Sort by Disk (now 487–558)
        click(&mut h, egui::pos2(520., 110.));
        // Collapse "Processes" (header row 9 at y 386)
        let row = egui::pos2(100., 400.);
        h.event(egui::Event::PointerMoved(row));
        h.run_steps(1);
        for _ in 0..2 {
            button(&mut h, row, true);
            button(&mut h, row, false);
        }
        h.run_steps(3);
        // Dropping the harness drops the app and flushes the settings writer
    }

    let saved = mc_core::config::Config::load(&path).unwrap();
    assert!(
        saved.apps_page_column_widths.contains("cpu=104"),
        "{}",
        saved.apps_page_column_widths
    );
    assert!(
        saved
            .apps_page_column_order
            .starts_with("name;cpu;network;memory;drive"),
        "{}",
        saved.apps_page_column_order
    );
    assert_eq!(saved.apps_page_sorting_column_name, "drive");
    assert_eq!(
        saved.apps_page_sorting_order,
        mc_core::config::SortOrder::Descending
    );
    assert!(
        saved.apps_page_expanded.contains("!processes"),
        "{}",
        saved.apps_page_expanded
    );

    let mut h = app_harness(path);
    wait_ready(&mut h);
    let image = h.render().expect("offscreen wgpu render unavailable");
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    image.save(out.join("win10-restored-state.png")).unwrap();
    // CPU separator restored at 340 (header gradient), the old one at 308 is gone
    assert_ne!(hex(&image, 340, 110), "#ffffff");
    assert_eq!(hex(&image, 308, 110), "#ffffff");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Backend app properties are untrusted metadata. Even when the name and command
/// wrap to many lines, the dialog must keep its title and Close control in the viewport.
#[test]
fn long_properties_metadata_keeps_footer_reachable() {
    for ppp in [1., 1.25] {
        let mut reading = mc_magpie::synthetic_readings(0, 20);
        let app = reading.running_apps.get_mut("org.example.Editor").unwrap();
        app.name = "Long translated application name ".repeat(40);
        app.command = "/usr/bin/app --very-long-argument ".repeat(120);
        let mut h = page_harness(
            "apps-page",
            Config {
                window_width: 760,
                window_height: 540,
                ..Default::default()
            },
            reading,
            ppp,
        );
        h.state_mut().as_mut().unwrap().open_dialog_for_test(Some(
            mc_ui::cx::Dialog::ProcessDetails("apps/hlocal/aorg.example.Editor".into()),
        ));
        h.run_steps(10);
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(760., 540.));
        assert!(drawn(&h, "Properties"), "title missing at {ppp}");
        assert!(drawn(&h, "Close"), "footer clipped at {ppp}");
        let close = h.get_by_label("Close").rect();
        assert!(
            viewport.contains_rect(close),
            "footer outside viewport: {close:?}"
        );
        click(&mut h, close.center());
        h.run_steps(5);
        assert!(!drawn(&h, "Properties"), "Close did not dismiss properties");
    }
}

/// Dialogs have one background, without a grey strip under the buttons.
#[test]
fn dialog_buttons_are_on_the_body_background() {
    let light = |app: &mut App| app.open_dialog_for_test(None);
    let dark = |app: &mut App| {
        app.configure_for_test(|config| config.theme = mc_core::config::Theme::Dark);
        app.open_dialog_for_test(None);
    };
    let check = |name, setup, background| {
        let image = render_with("apps-page", name, (1030., 705.), 0, setup);
        // Left of the buttons, over a coloured column of the table
        let pixel = image.get_pixel(345, 416);
        assert_eq!(&pixel.0[..3], &[background; 3], "{name}");
    };
    check("-dialog-light", light, 0xff);
    check("-dialog-dark", dark, 0x20);
}

/// Options → Language in both themes, for looking at; its geometry is tested with the picker.
#[test]
fn language_dialog_renders() {
    let light = |app: &mut App| app.open_language_dialog_for_test();
    let dark = |app: &mut App| {
        app.configure_for_test(|config| config.theme = mc_core::config::Theme::Dark);
        app.open_language_dialog_for_test();
    };
    render_with("apps-page", "-language-light", (1030., 705.), 0, light);
    render_with("apps-page", "-language-dark", (1030., 705.), 0, dark);
}

/// The drawn X is not text. Its custom interaction must expose a named
/// accessible control, independently of the dialog's ordinary Close footer.
#[test]
fn language_dialog_caption_close_is_accessibly_named() {
    let mut h = page_harness(
        "apps-page",
        Config::default(),
        mc_magpie::synthetic_readings(0, 20),
        1.25,
    );
    h.state_mut()
        .as_mut()
        .unwrap()
        .open_language_dialog_for_test();
    h.run_steps(8);
    let at = h.get_by_label("Close Window").rect().center();
    let footer = h.get_by_label("Close").rect().center();
    assert!(at.y < footer.y, "caption and footer not distinct");
    click(&mut h, at);
    h.run_steps(5);
    assert!(h.query_by_label("Close Window").is_none());
    assert!(h.query_by_label("Close").is_none());
}

/// Properties of a service with a journal, for looking at.
#[test]
fn service_details_dialog_renders() {
    render_with(
        "services-page",
        "-service-details",
        (1030., 705.),
        0,
        |app| {
            app.open_dialog_for_test(Some(mc_ui::cx::Dialog::ServiceDetails("system/s1".into())));
            app.handle_event_for_test(mc_magpie::Event::ServiceLogs {
                service_id: 1,
                logs: "started\n".repeat(40),
            });
        },
    );
}

/// Ctrl+A with what the backend reports.
#[test]
fn system_information_dialog_shows_the_known_values() {
    let mut harness =
        performance_harness(Default::default(), mc_magpie::synthetic_readings(1, 20), 1.);
    wait_ready(&mut harness);
    let app = harness.state_mut().as_mut().unwrap();
    app.open_dialog_for_test(Some(mc_ui::cx::Dialog::AboutSystem));
    // The answer of the fixture is empty
    std::thread::sleep(std::time::Duration::from_millis(200));
    harness.run_steps(3);
    let mut about = mc_magpie::About::default();
    about.os_info.pretty_name = Some("Example Linux".into());
    about.os_info.os_type = Some("Linux".into());
    about.os_info.kernel_release = Some("7.0.0-example".into());
    about.os_info.kernel_version = Some("#1 SMP PREEMPT_DYNAMIC ".repeat(4));
    about.de_info.desktop_environment = Some("KDE".into());
    about.de_info.windowing_system = Some("wayland".into());
    let app = harness.state_mut().as_mut().unwrap();
    app.handle_event_for_test(mc_magpie::Event::About(about));
    harness.run_steps(5);
    let shown = |text: &str| {
        harness
            .output()
            .shapes
            .iter()
            .any(|shape| match &shape.shape {
                egui::Shape::Text(shape) => shape.galley.job.text == text,
                _ => false,
            })
    };
    assert!(shown("Example Linux") && shown("wayland"));
    assert!(!shown("Package Manager"), "a row without a value");
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&out).unwrap();
    let image = harness.render().unwrap();
    image
        .save(out.join("win10-system-information.png"))
        .unwrap();
}

/// The caret of "Create new task" is black, one pixel thick and in the middle of the field.
#[test]
fn caret_is_thin_and_centred_in_the_field() {
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&out).unwrap();
    for scale in [1., 1.25, 1.5, 2.] {
        let readings = mc_magpie::synthetic_readings(1, 20);
        let mut harness = page_harness("apps-page", Config::default(), readings, scale);
        let app = harness.state_mut().as_mut().unwrap();
        app.open_dialog_for_test(None);
        harness.run_steps(5);
        let image = harness.render().unwrap();
        image
            .save(out.join(format!("win10-caret-{}.png", scale * 100.)))
            .unwrap();
        let label = harness
            .output()
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == "Open:" => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .expect("field label");
        // From the label to the right: the border of the field, the text "htop", the caret
        let y = (label.center().y * scale) as u32;
        let black = |x: u32, y: u32| image.get_pixel(x, y).0[..3].iter().all(|c| *c < 8);
        let blue = |x: u32, y: u32| image.get_pixel(x, y).0[..3] == [0x00, 0x78, 0xd7];
        let start = (label.right() * scale) as u32 + 2;
        let border = (start..start + 200).find(|&x| blue(x, y)).expect("border");
        // Higher than any letter
        let high = |x: u32| {
            let up = (0..y).rev().take_while(|&y| black(x, y)).count();
            let down = (y..).take_while(|&y| black(x, y)).count();
            (up + down) as f32 >= 14. * scale
        };
        let end = border + (60. * scale) as u32;
        let caret = (border..end).find(|&x| high(x)).expect("caret");
        let width = (caret..).take_while(|&x| high(x)).count();
        assert_eq!(width, f32::round(scale) as usize, "{scale}");
        let top = (0..y).rev().find(|&y| !black(caret, y)).unwrap() + 1;
        let bottom = (y..).find(|&y| !black(caret, y)).unwrap() - 1;
        let above = (0..top).rev().take_while(|&y| !blue(caret, y)).count();
        let below = (bottom + 1..).take_while(|&y| !blue(caret, y)).count();
        assert_eq!(above, below, "{scale}");
        assert!(above as f32 >= 2. * scale, "{scale}: {above}");
    }
}

/// At 125 % both arms of the expander arrows are equal, as at 100 %.
#[test]
fn expander_arrows_are_symmetric_at_a_fractional_scale() {
    let readings = mc_magpie::synthetic_readings(1, 20);
    let mut harness = page_harness("apps-page", Config::default(), readings, 1.25);
    let image = harness.render().unwrap();
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&out).unwrap();
    image.save(out.join("win10-arrows-125.png")).unwrap();
    // The expanders are the only `#a6a6a6` in these columns
    let ink = |y: u32| {
        (8..24)
            .filter(|&x| image.get_pixel(x, y).0[..3] == [0xa6, 0xa6, 0xa6])
            .collect::<Vec<u32>>()
    };
    let mut arrows = 0;
    let mut y = 180;
    while y + 20 < image.height() {
        let rows: Vec<_> = (y..y + 20)
            .map(ink)
            .take_while(|row| !row.is_empty())
            .collect();
        if !rows.is_empty() {
            let collapsed = rows.iter().all(|row| row.len() == 1);
            if collapsed {
                let mirrored: Vec<_> = rows.iter().rev().cloned().collect();
                assert_eq!(rows, mirrored, "arrow at y {y}");
            } else {
                let sides = rows[0][0] + rows[0][rows[0].len() - 1];
                for (depth, row) in rows.iter().enumerate() {
                    let left = rows[0][0] + depth as u32;
                    assert_eq!(
                        (row[0], row[row.len() - 1]),
                        (left, sides - left),
                        "{rows:?}"
                    );
                }
            }
            arrows += 1;
        }
        y += rows.len().max(1) as u32;
    }
    assert!(arrows >= 3, "{arrows}");
}

/// Keep the cheap direct single gear in the Services list at qualified and fallback scales:
/// PR25's expensive dual-gear atlas is for process/group and properties glyphs only.
#[test]
fn services_list_uses_the_lightweight_single_gear() {
    for ppp in [1., 1.25, 2.5] {
        let readings = mc_magpie::synthetic_readings(1, 20);
        let mut harness = page_harness("services-page", Config::default(), readings, ppp);
        harness.run_steps(3);
        // Verify the visible row actually paints the lightweight radial geometry, not an
        // absent icon or a double gear bypassing the atlas at the unsupported 250% DPI.
        let shapes = &harness.output().shapes;
        let first = shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Circle(c)
                if c.center.x < 40.
                    && (114. ..145.).contains(&c.center.y)
                    && (c.radius - 4.2).abs() < 0.1
                    && (c.stroke.width - 2.).abs() < 0.1 =>
            {
                Some(c.center)
            }
            _ => None,
        });
        let center = first.expect("visible first service row single-gear circle");
        let spokes = shapes
            .iter()
            .filter(|s| match &s.shape {
                egui::Shape::LineSegment { points, stroke } => {
                    (stroke.width - 2.2).abs() < 0.1
                        && (points[0].distance(center) - 4.5).abs() < 0.1
                        && (points[1].distance(center) - 7.).abs() < 0.1
                }
                _ => false,
            })
            .count();
        assert_eq!(spokes, 8, "eight teeth at {ppp}x");
        assert!(
            harness
                .ctx
                .tex_manager()
                .read()
                .allocated()
                .all(|(_, meta)| meta.name != "service-glyphs"),
            "Services-only view must not allocate the atlas at {ppp}x"
        );
        // Keep the actual visible screen leg rather than checking test-only drawing.
        if ppp == 1. {
            let frame = harness.render().expect("offscreen WGPU available");
            assert!(frame.width() > 0 && frame.height() > 0);
        }
    }
}

/// Ctrl+R on a selected service asks first; Enter cancels.
#[test]
fn service_confirmation_dialog_is_cancelled_by_enter() {
    let readings = mc_magpie::synthetic_readings(1, 20);
    let mut harness = page_harness("services-page", Config::default(), readings, 1.);
    let find = |harness: &Harness<'_, Option<App>>, text: &str| {
        harness
            .output()
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(shown) if shown.galley.job.text == text => {
                    Some(shown.visual_bounding_rect().center())
                }
                _ => None,
            })
    };
    let row = find(&harness, "sshd.service").unwrap();
    click(&mut harness, row);
    harness.run_steps(3);
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::R);
    harness.run_steps(8);
    assert!(find(&harness, "Restart anyway").is_some());
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&out).unwrap();
    let image = harness.render().unwrap();
    image
        .save(out.join("win10-service-confirmation.png"))
        .unwrap();
    harness.key_press(egui::Key::Enter);
    harness.run_steps(3);
    assert!(find(&harness, "Restart anyway").is_none());
}

#[test]
fn smart_data_dialog_fits_the_window_and_closes_with_escape() {
    use mc_magpie::magpie_types::disks::smart_data::{Ata, Data, Nvme, ata::Attribute};
    let event = |data| mc_magpie::Event::SmartData {
        disk_id: "disk".into(),
        data: Some(mc_magpie::SmartData {
            powered_on_seconds: 7_200_000,
            data: Some(data),
            ..Default::default()
        }),
    };
    let attribute = |id| Attribute {
        id,
        name: "reallocated-sector-count".into(),
        value: 100,
        worst: 100,
        threshold: 10,
        pretty: 1234,
        pretty_unit: 3,
        ..Default::default()
    };
    let ata = || {
        Data::Ata(Ata {
            attributes: (1..40).map(attribute).collect(),
        })
    };
    for (size, name) in [((1030, 705), "smart-ata"), ((640, 420), "smart-ata-small")] {
        let mut harness = event_dialog(event(ata()), size, name);
        assert!(
            drawn(&harness, "Smart Data") && drawn(&harness, "Close"),
            "{name}"
        );
        harness.key_press(egui::Key::Escape);
        harness.run_steps(3);
        assert!(!drawn(&harness, "Smart Data"), "{name}");
    }
    let nvme = Nvme {
        percent_used: Some(12),
        avail_spare: Some(100),
        power_cycles: Some(345),
        temp_sensors: vec![310, 320],
        ..Default::default()
    };
    let harness = event_dialog(event(Data::Nvme(nvme)), (1030, 705), "smart-nvme");
    assert!(drawn(&harness, "Close"));
}

/// A narrow usable viewport must not make ATA health columns or the footer
/// unreachable. Exercise the actual backend-event → SMART dialog route.
#[test]
fn smart_ata_columns_remain_reachable_on_compact_viewport() {
    use mc_magpie::magpie_types::disks::smart_data::{Ata, Data, ata::Attribute};
    let event = mc_magpie::Event::SmartData {
        disk_id: "disk".into(),
        data: Some(mc_magpie::SmartData {
            data: Some(Data::Ata(Ata {
                attributes: vec![Attribute {
                    id: 5,
                    name: "reallocated-sector-count".into(),
                    value: 100,
                    worst: 100,
                    threshold: 10,
                    ..Default::default()
                }],
            })),
            ..Default::default()
        }),
    };
    let mut h = event_dialog(event, (300, 240), "smart-ata-compact");
    assert!(drawn(&h, "Smart Data"), "title clipped");
    assert!(drawn(&h, "Close"), "footer clipped");
    // Expose the table beneath the summary, then scroll its header horizontally.
    let center = h.get_by_label("Close").rect().center();
    h.hover_at(egui::pos2(150., center.y - 60.));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0., -2000.),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(12);
    let at = h
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text)
                if text.galley.job.text == "ID"
                    && shape.clip_rect.contains_rect(text.visual_bounding_rect()) =>
            {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
        .expect("ATA header must be reachable");
    h.hover_at(at);
    for _ in 0..3 {
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(-2000., 0.),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(12);
    }
    assert!(drawn(&h, "Assessment"), "last ATA column not reachable");
    assert!(drawn(&h, "Ok"), "last ATA column value not reachable");
    assert!(drawn(&h, "Close"), "footer clipped after scroll");
    click(&mut h, center);
    h.run_steps(5);
    assert!(!drawn(&h, "Smart Data"));
}

#[test]
fn smart_failure_dialog_closes_with_enter() {
    let event = mc_magpie::Event::SmartData {
        disk_id: "disk".into(),
        data: None,
    };
    let mut harness = event_dialog(event, (1030, 705), "smart-failure");
    assert!(drawn(&harness, "Failed To Get SMART Data"));
    harness.key_press(egui::Key::Enter);
    harness.run_steps(3);
    assert!(!drawn(&harness, "Failed To Get SMART Data"));
}

#[test]
fn eject_failure_dialog_lists_the_blockers_and_enter_closes_it() {
    use mc_magpie::magpie_types::disks::error_eject_failed::Blocker;
    let blocker = |pid, files: &[&str]| Blocker {
        pid,
        files: files.iter().map(|file| file.to_string()).collect(),
        dirs: vec![],
    };
    let event = mc_magpie::Event::EjectResult {
        disk_id: "disk".into(),
        result: Err(mc_magpie::ErrorEjectFailed {
            blockers: vec![
                blocker(4001, &["/mnt/disk/a.txt", "/mnt/disk/b.txt"]),
                blocker(
                    4002,
                    &[
                        "/mnt/disk/a long path/that wraps/because/it is/longer/than the dialog/movie.mkv",
                    ],
                ),
            ],
        }),
    };
    let mut harness = event_dialog(event, (1030, 705), "eject-failure");
    assert!(drawn(&harness, "PID 4001") && drawn(&harness, "PID 4002"));
    assert!(drawn(&harness, "/mnt/disk/a.txt\n/mnt/disk/b.txt") && drawn(&harness, "Kill All"));
    harness.key_press(egui::Key::Enter);
    harness.run_steps(3);
    assert!(!drawn(&harness, "Failed To Eject"));
}

/// Three eject actions exceed the compact footer width, especially in translated
/// locales. All remain fully visible in the compact viewport, not beyond an edge.
#[test]
fn eject_actions_fit_compact_viewport_in_long_translations() {
    use mc_core::i18n::{LoadedLanguage, LocaleChoice, i18n};
    use mc_magpie::magpie_types::disks::error_eject_failed::Blocker;
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let locales = std::env::temp_dir().join(format!("tm-eject-{}", std::process::id()));
    for language in ["en", "de", "ru"] {
        let choice = if language == "en" {
            LocaleChoice::English
        } else {
            let dir = locales.join(language).join("LC_MESSAGES");
            std::fs::create_dir_all(&dir).unwrap();
            assert!(
                std::process::Command::new("msgfmt")
                    .arg("-o")
                    .arg(dir.join("taskmanager.mo"))
                    .arg(root.join(format!("po/{language}.po")))
                    .status()
                    .unwrap()
                    .success()
            );
            LocaleChoice::from_id(language)
        };
        let catalog = LoadedLanguage::load(&locales, choice);
        assert!(!catalog.unavailable());
        catalog.activate();
        let event = mc_magpie::Event::EjectResult {
            disk_id: "disk".into(),
            result: Err(mc_magpie::ErrorEjectFailed {
                blockers: vec![Blocker {
                    pid: 4001,
                    files: vec!["/mnt/disk/test.txt".into()],
                    dirs: vec![],
                }],
            }),
        };
        let mut h = event_dialog(event, (300, 240), &format!("eject-compact-{language}"));
        let titles = ["Close", "Retry", "Kill All"].map(i18n);
        if language != "en" {
            assert_ne!(
                titles[2], "Kill All",
                "{language}: missing actual translation"
            );
        }
        let visible = titles.each_ref().map(|label| drawn(&h, label));
        if visible == [true; 3] {
            let close = h.get_by_label(titles[0].as_str()).rect().center();
            click(&mut h, close);
            h.run_steps(5);
            assert!(!drawn(&h, &i18n("Failed To Eject")));
        }
        LoadedLanguage::load(&locales, LocaleChoice::English).activate();
        assert_eq!(visible, [true; 3], "{language} compact: {titles:?}");
    }
    let _ = std::fs::remove_dir_all(&locales);
}

#[test]
fn fatal_error_dialog_cannot_be_dismissed() {
    let event = mc_magpie::Event::Fatal("The daemon could not be started. ".repeat(6));
    let mut harness = event_dialog(event, (1030, 705), "fatal-error");
    harness.key_press(egui::Key::Escape);
    harness.run_steps(3);
    assert!(drawn(&harness, "A fatal error has occurred") && drawn(&harness, "Quit"));
}

/// The hardware monitoring dialog in both themes and in the smallest window, for looking at.
#[test]
fn hardware_dialog_renders() {
    let light = |app: &mut App| app.open_hardware_dialog_for_test();
    let dark = |app: &mut App| {
        app.configure_for_test(|config| config.theme = mc_core::config::Theme::Dark);
        app.open_hardware_dialog_for_test();
    };
    render_with("apps-page", "-hardware-light", (1030., 705.), 0, light);
    render_with("apps-page", "-hardware-dark", (1030., 705.), 0, dark);
    render_with("apps-page", "-hardware-small", (300., 240.), 0, light);
}

/// A resized window keeps its size after a restart (the size is read from the content area,
/// which is known on Wayland too).
#[test]
fn window_size_survives_restart() {
    let dir = std::env::temp_dir().join(format!("mc-size-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    mc_core::config::Config {
        window_selected_page: "apps-page".into(),
        ..Default::default()
    }
    .save(&path)
    .unwrap();

    {
        let mut h = app_harness(path.clone());
        wait_ready(&mut h);
        h.set_size(egui::vec2(1200., 800.));
        // 30 × 1/60s advances the synthetic clock past the 350ms settling
        // interval, just as a completed native resize would.
        h.run_steps(30);
        // A size below the minimum (e.g. while minimized) is not stored
        h.set_size(egui::vec2(100., 50.));
        h.run_steps(3);
    }
    let saved = mc_core::config::Config::load(&path).unwrap();
    assert_eq!((saved.window_width, saved.window_height), (1200, 800));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn performance_cpu_hover_preserves_menu_and_summary() {
    let mut h = performance_harness(
        Config {
            performance_page_cpu_graph: 2,
            performance_page_cpu_graph_bottom: 0,
            ..Default::default()
        },
        mc_magpie::synthetic_readings(0, 50),
        1.,
    );
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&out).unwrap();
    let cpu0 = egui::pos2(300., 200.);
    let cpu1 = egui::pos2(500., 200.);
    h.hover_at(cpu0);
    h.run_steps(40);
    assert!(h.query_by_label("CPU 0").is_some());
    assert!(h.query_by_label("CPU 1").is_none());
    let first_tip = h.get_by_label("CPU 0").rect();
    let offset = first_tip.min - cpu0;
    assert!(
        (0. ..=12.).contains(&offset.x),
        "CPU tooltip near pointer: {first_tip:?}"
    );
    assert!(
        (12. ..=28.).contains(&offset.y),
        "CPU tooltip below pointer: {first_tip:?}"
    );
    let moved_cpu0 = cpu0 + egui::vec2(40., 20.);
    h.hover_at(moved_cpu0);
    h.run_steps(40);
    let moved_tip = h.get_by_label("CPU 0").rect();
    assert_eq!(
        moved_tip.min - first_tip.min,
        moved_cpu0 - cpu0,
        "tooltip follows the pointer inside the same graph cell"
    );
    h.hover_at(cpu1);
    h.run_steps(40);
    assert!(h.query_by_label("CPU 1").is_some());
    assert!(h.query_by_label("CPU 0").is_none());
    let image = h.render().expect("offscreen wgpu render unavailable");
    image
        .save(out.join("win10-performance-cpu-hover.png"))
        .unwrap();
    assert_eq!(hex(&image, 241, 200), "#117dbb", "CPU 0 left edge");
    assert_eq!(hex(&image, 433, 200), "#117dbb", "CPU 1 left edge");

    // Hover-only graph regions must leave the page's secondary click intact.
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos: cpu1,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(1);
    }
    h.run_steps(4);
    for label in ["Change Top Graph To", "Graph summary view", "View", "Copy"] {
        assert!(
            h.output().shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text)
                    if text.galley.job.text == label && text.pos.y > cpu1.y)
            }),
            "CPU context menu is missing {label}"
        );
    }
    h.render()
        .unwrap()
        .save(out.join("win10-performance-cpu-hover-menu.png"))
        .unwrap();
    let view_text = h
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == "View" && text.pos.y > cpu1.y => {
                Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
            }
            _ => None,
        })
        .expect("context-menu View row, not the top menubar");
    h.hover_at(view_text.center());
    h.run_steps(4);
    let memory_text = h
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text)
                if text.galley.job.text == "Memory" && text.pos.x > view_text.right() =>
            {
                Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
            }
            _ => None,
        })
        .expect("View submenu renders the Memory device");
    click(&mut h, memory_text.center());
    h.run_steps(4);
    assert_eq!(
        h.state()
            .as_ref()
            .unwrap()
            .config()
            .performance_selected_page,
        "memory",
        "context-menu View switches the performance device"
    );
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert!(!h.output().shapes.iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == "Graph summary view")
    }));
    h.key_press(egui::Key::F1);
    h.run_steps(4);
    assert_eq!(
        h.state()
            .as_ref()
            .unwrap()
            .config()
            .performance_selected_page,
        "cpu"
    );

    h.hover_at(cpu0);
    h.run_steps(40); // Start a fresh primary-click sequence after the secondary click.
    click(&mut h, cpu0);
    click(&mut h, cpu0);
    h.run_steps(4);
    assert_eq!(h.ctx.content_rect().size(), egui::vec2(400., 380.));
    let summary_cpu0 = egui::pos2(60., 60.);
    h.hover_at(summary_cpu0);
    h.run_steps(50); // Device switching expires the grace period; allow the initial 0.6 s delay.
    assert!(h.query_by_label("CPU 0").is_some(), "CPU hover in summary");
    let summary_offset = h.get_by_label("CPU 0").rect().min - summary_cpu0;
    assert!(
        (0. ..=12.).contains(&summary_offset.x),
        "summary tooltip near pointer"
    );
    assert!(
        (12. ..=28.).contains(&summary_offset.y),
        "summary tooltip below pointer"
    );
    let summary = h.render().expect("offscreen wgpu render unavailable");
    summary
        .save(out.join("win10-performance-cpu-summary-hover.png"))
        .unwrap();
    assert_eq!(hex(&summary, 13, 60), "#117dbb", "summary graph edge");
    click(&mut h, summary_cpu0);
    click(&mut h, summary_cpu0);
    h.run_steps(4);
    assert_eq!(h.ctx.content_rect().size(), egui::vec2(1030., 705.));
    h.remove_cursor();
    h.run_steps(3);
    let restored = h.render().expect("offscreen wgpu render unavailable");
    assert_eq!(hex(&restored, 212, 600), "#d9d9d9", "sidebar restored");
    assert_eq!(hex(&restored, 241, 200), "#117dbb", "CPU page restored");
    for x in 1..1029 {
        assert_eq!(
            hex(&restored, x, 655),
            "#ffffff",
            "no Performance footer separator at {x}"
        );
    }
}

#[test]
fn performance_memory_composition_regions_and_ram_hover() {
    use mc_core::format::{DataType, to_human_readable_nice};

    let reading = mc_magpie::synthetic_readings(0, 50);
    let mem = &reading.mem_info;
    let gib = 1024 * 1024 * 1024;
    let bytes = [
        mem.mem_total - mem.mem_available - gib,
        7 * gib,
        gib,
        gib / 2,
        mem.mem_free,
    ];
    assert_eq!(bytes.iter().sum::<u64>(), mem.mem_total);
    let values = bytes.map(|v| to_human_readable_nice(v as f32, &DataType::MemoryBytes));
    let overview = format!(
        "Other: {}\nCache: {}\nShared: {}\nBuff: {}\nFree: {}",
        values[0], values[1], values[2], values[3], values[4]
    );
    let mut h = performance_harness(
        Config {
            performance_selected_page: "memory".into(),
            ..Default::default()
        },
        reading,
        1.,
    );
    let image = h.render().expect("offscreen wgpu render unavailable");
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&out).unwrap();
    image
        .save(out.join("win10-performance-memory-composition.png"))
        .unwrap();
    // The 52-point bar has exclusive bounds [241, 1005) × [389, 441); swap follows below.
    let edges = [241, 580, 747, 771, 783, 1005];
    for x in 241..1005 {
        for y in [389, 440] {
            assert_eq!(hex(&image, x, y), "#8b12ae", "composition frame ({x},{y})");
        }
        let expected = if edges[..5].contains(&x) || x == 1004 {
            "#8b12ae"
        } else if x < 783 {
            "#f4f2f4"
        } else {
            "#ffffff"
        };
        assert_eq!(
            hex(&image, x, 414),
            expected,
            "composition boundary/fill at {x}"
        );
    }
    assert_eq!(hex(&image, 1005, 414), "#ffffff", "exclusive right edge");
    assert_eq!(hex(&image, 990, 388), "#ffffff", "above composition");
    assert_eq!(hex(&image, 990, 441), "#ffffff", "below composition");

    for (index, (category, explanation)) in [
        ("Other", "MemAvailable"),
        ("Cache", "SReclaimable"),
        ("Shared", "Shmem"),
        ("Buff", "Buffers"),
        ("Free", "ZFS ARC"),
    ]
    .into_iter()
    .enumerate()
    {
        let x = (edges[index] + edges[index + 1]) as f32 / 2.;
        h.hover_at(egui::pos2(x, 414.));
        h.run_steps(40);
        let header = format!("{category} ({})\n\n", values[index]);
        let tooltip_node = h
            .query_by_label_contains(&header)
            .unwrap_or_else(|| panic!("no selected {category} tooltip at x={x}"));
        if index == 0 {
            let rect = tooltip_node.rect();
            let offset = rect.min - egui::pos2(x, 414.);
            assert!(
                (0. ..=12.).contains(&offset.x),
                "composition tooltip near pointer: {rect:?}"
            );
            assert!(
                (12. ..=28.).contains(&offset.y),
                "composition tooltip below pointer: {rect:?}"
            );
        }
        let tooltip = tooltip_node.value().unwrap();
        assert!(
            tooltip.starts_with(&header),
            "selected region must lead the tooltip"
        );
        assert!(tooltip.contains(explanation), "definition of {category}");
        assert!(tooltip.contains(&overview), "all-five byte overview");
    }
    h.render()
        .unwrap()
        .save(out.join("win10-performance-memory-composition-hover.png"))
        .unwrap();
    let ram_pointer = egui::pos2(300., 200.);
    h.hover_at(ram_pointer);
    h.run_steps(40);
    let ram_node = h.get_by_label_contains("MemAvailable");
    let offset = ram_node.rect().min - ram_pointer;
    assert!((0. ..=12.).contains(&offset.x), "RAM tooltip near pointer");
    assert!(
        (12. ..=28.).contains(&offset.y),
        "RAM tooltip below pointer"
    );
    let ram_tip = ram_node.value().unwrap();
    assert!(
        !ram_tip.starts_with("Used ("),
        "RAM graph has its own explanation"
    );
    h.render()
        .unwrap()
        .save(out.join("win10-performance-memory-ram-hover.png"))
        .unwrap();
    h.hover_at(egui::pos2(995., 200.));
    h.run_steps(40);
    let edge_tip = h.get_by_label_contains("MemAvailable").rect();
    assert!(
        h.ctx.content_rect().contains_rect(edge_tip),
        "long tooltip stays inside the window: {edge_tip:?}"
    );
    assert!(
        (12. ..=28.).contains(&(edge_tip.top() - 200.)),
        "edge fitting keeps the tooltip by the pointer, not at the graph bottom"
    );
    h.render()
        .unwrap()
        .save(out.join("win10-performance-memory-ram-hover-edge.png"))
        .unwrap();
}

#[test]
fn memory_in_use_preview_renders_at_minimum_and_default_size() {
    for (width, height, theme, suffix) in [
        (1030, 705, mc_core::config::Theme::Light, "light"),
        (760, 540, mc_core::config::Theme::Light, "minimum"),
        (1030, 705, mc_core::config::Theme::Dark, "dark"),
    ] {
        let reading = mc_magpie::synthetic_readings(0, 20);
        let expected = mc_core::memory::MemoryUsage::from_memory(&reading.mem_info);
        let mut h = performance_harness(
            Config {
                performance_selected_page: "memory".into(),
                window_width: width,
                window_height: height,
                theme,
                ..Default::default()
            },
            reading,
            1.,
        );
        for label in ["In use", "Available", "Committed", "Cached"] {
            assert!(
                h.output().shapes.iter().any(|s| matches!(&s.shape,
                egui::Shape::Text(t) if t.galley.job.text == label)),
                "missing {label}"
            );
        }
        assert_eq!(expected.occupied + expected.free, expected.total);
        assert_eq!(expected.in_use + expected.available, expected.total);
        let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
        std::fs::create_dir_all(&out).unwrap();
        h.render()
            .unwrap()
            .save(out.join(format!("memory-in-use-preview-{suffix}.png")))
            .unwrap();
    }
}

#[test]
fn sidebar_models_elide_and_hover_keeps_complete_identity_and_readings() {
    let mut reading = mc_magpie::synthetic_readings(0, 20);
    reading.mem_info.max_devices = reading.mem_devices.len() as u64;
    let cpu = "Intel Core i5-14600KF long complete processor model";
    reading.cpu.name = Some(cpu.into());
    for module in &mut reading.mem_devices {
        module.manufacturer = Some("G.Skill".into());
        module.part_number = Some("F4-3200C14-8GTZSW".into());
    }
    let mut h = performance_harness(
        Config {
            performance_selected_page: "memory".into(),
            ..Default::default()
        },
        reading,
        1.,
    );
    assert!(h.output().shapes.iter().any(|s| matches!(&s.shape,
        egui::Shape::Text(t) if t.pos.x < 210. && t.galley.job.text.starts_with("Intel Core") && t.galley.job.text.ends_with('…'))));
    h.hover_at(egui::pos2(110., 125.));
    h.run_steps(40);
    let tip = h.get_by_label_contains(cpu).value().unwrap();
    assert!(tip.contains("50%") && tip.contains("GHz"));
    h.hover_at(egui::pos2(110., 180.));
    h.run_steps(40);
    let tip = h
        .get_by_label_contains("G.Skill F4-3200C14-8GTZSW")
        .value()
        .unwrap();
    assert!(tip.contains("GiB") && tip.contains('%'));
    h.remove_cursor();
    h.run_steps(2);
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ui-snapshots/sidebar-device-models.png");
    h.render().unwrap().save(out).unwrap();
}

#[test]
fn memory_capacity_heading_is_compact_and_hover_explains_difference() {
    let mut reading = mc_magpie::synthetic_readings(0, 20);
    reading.mem_info.mem_total = 31 * 1024 * 1024 * 1024;
    reading.mem_info.max_devices = reading.mem_devices.len() as u64;
    let config = Config {
        performance_selected_page: "memory".into(),
        ..Default::default()
    };
    let mut h = performance_harness(config.clone(), reading.clone(), 1.);
    let title = h
        .output()
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t)
                if t.pos.y < 130.
                    && t.pos.x > 700.
                    && t.galley.job.text == "32 GiB · SO-DIMM DDR5" =>
            {
                Some(t.pos)
            }
            _ => None,
        })
        .expect("heading contains capacity, package and memory technology");
    h.hover_at(title + egui::vec2(12., 8.));
    h.run_steps(40);
    let text = h
        .get_by_label_contains("Installed: 32.0 GiB")
        .value()
        .unwrap();
    assert!(text.contains("OS-managed RAM: 31.0 GiB"));
    assert!(text.contains("SO-DIMM DDR5"));
    assert!(text.contains("Outside OS-managed RAM: 1.00 GiB"));
    assert!(text.contains("firmware reservations and early kernel allocations"));
    let pos = title + egui::vec2(12., 8.);
    button(&mut h, pos, true);
    button(&mut h, pos, false);
    assert!(h.output().platform_output.commands.iter().any(|command| {
        matches!(command, egui::OutputCommand::CopyText(value) if value == "32 GiB · SO-DIMM DDR5")
    }));
    // egui suppresses hover tooltips immediately after a click until the pointer
    // moves again. Re-hover while the standard copy highlight is still active.
    h.run_steps(8);
    h.hover_at(pos + egui::vec2(1., 0.));
    h.run_steps(2);
    assert!(h.query_by_label_contains("Copied").is_some());
    let (_, until) = h.ctx.data(|data| {
        data.get_temp::<(egui::Id, f64)>(egui::Id::new("metadata-copy-highlight"))
            .expect("copy starts the single metadata highlight")
    });
    h.run_steps(60);
    assert!(h.ctx.input(|input| input.time) >= until);
    let text = h
        .get_by_label_contains("Installed: 32.0 GiB")
        .value()
        .unwrap();
    assert!(text.contains("Click to copy"));
    assert!(text.contains("firmware reservations and early kernel allocations"));
    assert!(h.query_by_label_contains("Copied").is_none());
    reading.mem_devices.pop();
    let mut unknown = performance_harness(config, reading, 1.);
    unknown.hover_at(egui::pos2(975., 118.));
    unknown.run_steps(40);
    let text = unknown
        .get_by_label_contains("Installed capacity cannot be determined reliably")
        .value()
        .unwrap();
    assert!(text.contains("OS-managed RAM: 31.0 GiB"));
    assert!(!text.contains("Outside OS-managed RAM:"));
}

#[test]
fn performance_memory_composition_hidpi_logical_geometry() {
    let mut h = performance_harness(
        Config {
            performance_selected_page: "memory".into(),
            ..Default::default()
        },
        mc_magpie::synthetic_readings(0, 50),
        2.,
    );
    assert_eq!(h.ctx.content_rect().size(), egui::vec2(1030., 705.));
    let image = h.render().expect("offscreen wgpu render unavailable");
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&out).unwrap();
    image
        .save(out.join("win10-performance-memory-composition-2x.png"))
        .unwrap();
    assert_eq!(image.dimensions(), (2060, 1410));
    // Physical pixels verify the same logical bar, including two-pixel square lines.
    for x in 482..2010 {
        for y in [778, 779, 880, 881] {
            assert_eq!(hex(&image, x, y), "#8b12ae", "2x bar frame ({x},{y})");
        }
        let logical_x = x / 2;
        let expected = if [241, 580, 747, 771, 783, 1004].contains(&logical_x) {
            "#8b12ae"
        } else if logical_x < 783 {
            "#f4f2f4"
        } else {
            "#ffffff"
        };
        assert_eq!(hex(&image, x, 828), expected, "2x composition at {x}");
    }
    assert_eq!(hex(&image, 2010, 828), "#ffffff", "2x exclusive right edge");
    assert_eq!(hex(&image, 1980, 777), "#ffffff", "above 2x bar");
    assert_eq!(hex(&image, 1980, 882), "#ffffff", "below 2x bar");
}

#[test]
fn performance_memory_swap_block_and_visibility() {
    fn has_text(h: &Harness<'static, Option<App>>, label: &str) -> bool {
        h.output().shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == label)
        })
    }
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&out).unwrap();
    let config = Config {
        performance_selected_page: "memory".into(),
        ..Default::default()
    };

    // Synthetic swap: 1 of 8 GiB used, zram0 holds 768 MiB in 256 MiB, no zswap pool.
    let mut h = performance_harness(config.clone(), mc_magpie::synthetic_readings(0, 50), 1.);
    let image = h.render().expect("offscreen wgpu render unavailable");
    image
        .save(out.join("win10-performance-memory-swap.png"))
        .unwrap();
    // The 20-point bar has exclusive bounds [241, 1005) × [478, 498); 1/8 ends at x 337.
    for x in 241..1005 {
        for y in [478, 497] {
            assert_eq!(hex(&image, x, y), "#8b12ae", "swap bar frame ({x},{y})");
        }
        let expected = if x == 241 || x == 337 || x == 1004 {
            "#8b12ae"
        } else if x < 337 {
            "#f4f2f4"
        } else {
            "#ffffff"
        };
        assert_eq!(hex(&image, x, 488), expected, "swap bar fill at {x}");
    }
    assert_eq!(hex(&image, 990, 477), "#ffffff", "above swap bar");
    assert!(has_text(&h, "Swap usage"));
    assert!(has_text(&h, "1.00 GiB / 8.00 GiB (13%)"));
    assert!(has_text(&h, "zram · RAM compression"));
    assert!(has_text(&h, "3.0×"));
    assert!(
        !has_text(&h, "zswap · Compressed cache"),
        "an empty zswap pool takes no row"
    );

    h.hover_at(egui::pos2(300., 488.));
    h.run_steps(40);
    let tooltip = h
        .get_by_label_contains("Logical swap slots")
        .value()
        .unwrap();
    assert!(tooltip.contains("/dev/zram0: 768 MiB of 4.00 GiB, priority 100"));
    assert!(tooltip.contains("/swapfile: 256 MiB of 4.00 GiB, priority -2"));
    h.hover_at(egui::pos2(300., 507.));
    h.run_steps(40);
    let tooltip = h.get_by_label_contains("zram (3.0×)").value().unwrap();
    assert!(tooltip.contains("Saved: 512 MiB"));
    h.render()
        .unwrap()
        .save(out.join("win10-performance-memory-swap-hover.png"))
        .unwrap();

    // Without swap the whole block, its caption and the menu toggle disappear.
    let mut reading = mc_magpie::synthetic_readings(0, 50);
    reading.mem_info.swap_total = 0;
    reading.mem_info.swap_free = 0;
    reading.mem_info.swap_devices.clear();
    let mut h = performance_harness(config, reading, 1.);
    let image = h.render().expect("offscreen wgpu render unavailable");
    image
        .save(out.join("win10-performance-memory-no-swap.png"))
        .unwrap();
    for label in [
        "Swap usage",
        "zram · RAM compression",
        "zswap · Compressed cache",
    ] {
        assert!(!has_text(&h, label), "{label} is hidden without swap");
    }
    // Composition takes the place right above the statistics: [464, 516).
    assert_eq!(hex(&image, 300, 464), "#8b12ae", "composition top");
    assert_eq!(hex(&image, 300, 515), "#8b12ae", "composition bottom");
    assert_eq!(
        hex(&image, 300, 516),
        "#ffffff",
        "nothing below composition"
    );
    h.hover_at(egui::pos2(600., 300.));
    h.event(egui::Event::PointerButton {
        pos: egui::pos2(600., 300.),
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.event(egui::Event::PointerButton {
        pos: egui::pos2(600., 300.),
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(4);
    assert!(has_text(&h, "Graph summary view"), "context menu is open");
    assert!(!has_text(&h, "Show Swap Usage"));
}

#[test]
fn performance_disk_transfer_strip_and_graph_hover() {
    use mc_ui::win10::{metrics as m, paint::Font};

    let mut h = performance_harness(
        Config {
            performance_selected_page: "disk-nvme0n1".into(),
            ..Default::default()
        },
        mc_magpie::synthetic_readings(0, 50),
        1.,
    );
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&out).unwrap();
    for (name, size, lower_top, lower_bottom, right) in [
        ("default", egui::vec2(1030., 705.), 399, 465, 1004),
        ("minimum", egui::vec2(760., 540.), 234, 300, 734),
        ("tall", egui::vec2(1030., 785.), 479, 545, 1004),
    ] {
        h.set_size(size);
        h.remove_cursor();
        h.run_steps(4);
        let image = h.render().expect("offscreen wgpu render unavailable");
        image
            .save(out.join(format!("win10-performance-disk-{name}.png")))
            .unwrap();
        assert_eq!(lower_bottom - lower_top, 66);
        for y in lower_top..lower_bottom {
            assert_eq!(hex(&image, 241, y), "#4da60c", "{name} lower left at {y}");
            assert_eq!(
                hex(&image, right, y),
                "#4da60c",
                "{name} lower right at {y}"
            );
        }
        for x in 241..=right {
            assert_eq!(hex(&image, x, lower_top), "#4da60c", "{name} lower top");
            assert_eq!(
                hex(&image, x, lower_bottom - 1),
                "#4da60c",
                "{name} lower bottom"
            );
        }
        assert_eq!(hex(&image, 300, 151), "#4da60c", "{name} upper top");
        assert_eq!(
            hex(&image, 300, lower_top - 38),
            "#4da60c",
            "{name} upper bottom"
        );
        assert_eq!(
            hex(&image, 300, lower_top - 37),
            "#ffffff",
            "{name} gap after upper graph"
        );
        assert_eq!(
            hex(&image, 300, lower_bottom),
            "#ffffff",
            "{name} strip ends before stats"
        );
        let [read, write, active, response] = [
            "Read speed",
            "Write speed",
            "Active time",
            "Avg. response time",
        ]
        .map(|label| {
            h.output()
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == label => Some(text.pos),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{name} disk statistic is missing {label}"))
        });
        assert_eq!(read.y, write.y, "{name} transfer labels share a row");
        for (label, text, column, dashed) in [
            ("Read speed", read, active, false),
            ("Write speed", write, response, true),
        ] {
            assert_eq!(
                text.x - m::STAT_LEGEND_TEXT_DX,
                column.x,
                "{name} {label} text is indented from its aligned column origin"
            );
            let x = (text.x - m::STAT_LEGEND_TEXT_DX) as i32;
            let y = (text.y + Font::Body.cap_offset()) as i32;
            // Include the white rim: exactly 2 px wide and 40 px tall, with Write 3 on/3 off.
            for dy in -1..=40 {
                for dx in -1..=2 {
                    let expected =
                        if (0..2).contains(&dx) && (0..40).contains(&dy) && (!dashed || dy % 6 < 3)
                        {
                            "#4da60c"
                        } else {
                            "#ffffff"
                        };
                    assert_eq!(
                        hex(&image, (x + dx) as u32, (y + dy) as u32),
                        expected,
                        "{name} {label} legend offset ({dx},{dy})"
                    );
                }
            }
        }

        if name == "default" {
            h.hover_at(egui::pos2(300., 200.));
            h.run_steps(40);
            assert!(
                h.query_by_label(
                    "Percentage of time the drive is processing read or write requests"
                )
                .is_some()
            );
            let rect = h
                .get_by_label("Percentage of time the drive is processing read or write requests")
                .rect();
            let offset = rect.min - egui::pos2(300., 200.);
            assert!(
                (0. ..=12.).contains(&offset.x),
                "Disk active-time tooltip near pointer"
            );
            assert!(
                (12. ..=28.).contains(&offset.y),
                "Disk active-time tooltip below pointer"
            );
            h.hover_at(egui::pos2(300., 430.));
            h.run_steps(40);
            assert!(
                h.query_by_label("Read and write activity on this drive")
                    .is_some()
            );
            let rect = h
                .get_by_label("Read and write activity on this drive")
                .rect();
            let offset = rect.min - egui::pos2(300., 430.);
            assert!(
                (0. ..=12.).contains(&offset.x),
                "Disk transfer tooltip near pointer"
            );
            assert!(
                (12. ..=28.).contains(&offset.y),
                "Disk transfer tooltip below pointer"
            );
            h.render()
                .unwrap()
                .save(out.join("win10-performance-disk-transfer-hover.png"))
                .unwrap();
        }
    }
}

#[test]
fn performance_memory_minimum_overflow_scroll_and_reset() {
    use mc_core::format::{DataType, to_human_readable_nice};

    let mut reading = mc_magpie::synthetic_readings(0, 50);
    reading.mem_info.zswapped = 32 * 1024 * 1024;
    reading.mem_info.zswap = 16 * 1024 * 1024;
    let h_bytes = |v: u64| to_human_readable_nice(v as f32, &DataType::MemoryBytes);
    let zswap_detail = format!(
        "{} in {} RAM",
        h_bytes(reading.mem_info.zswapped),
        h_bytes(reading.mem_info.zswap)
    );
    let mut h = performance_harness(
        Config {
            window_width: 760,
            window_height: 540,
            performance_selected_page: "memory".into(),
            performance_page_memory_swap_visible: true,
            ..Default::default()
        },
        reading,
        1.,
    );
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&out).unwrap();
    let initial = h.render().expect("offscreen wgpu render unavailable");
    initial
        .save(out.join("win10-performance-memory-minimum-extras.png"))
        .unwrap();
    assert_eq!(
        hex(&initial, 300, 329),
        "#8b12ae",
        "initial composition top"
    );
    assert_eq!(
        hex(&initial, 300, 380),
        "#8b12ae",
        "initial 52-point composition bottom"
    );
    assert_eq!(hex(&initial, 241, 151), "#8b12ae", "52-point RAM top");
    assert_eq!(hex(&initial, 241, 202), "#8b12ae", "52-point RAM bottom");
    assert_eq!(hex(&initial, 241, 240), "#8b12ae", "52-point Swap top");
    assert_eq!(hex(&initial, 241, 291), "#8b12ae", "52-point Swap bottom");
    let in_use = h
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == "In use" => Some(text.pos),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        in_use.y + mc_ui::win10::paint::Font::Body.cap_offset(),
        503.,
        "stats start at 498, caption at 503"
    );
    assert_eq!(hex(&initial, 241, 418), "#8b12ae", "swap bar top");
    assert_eq!(hex(&initial, 241, 437), "#8b12ae", "swap bar bottom");

    h.hover_at(egui::pos2(300., 350.));
    h.run_steps(40);
    assert!(h.query_by_label_contains("Other (").is_some());
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0., -132.),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(40);
    assert!(
        h.query_by_label_contains("Other (").is_none(),
        "scrolled bar no longer under cursor"
    );
    h.hover_at(egui::pos2(300., 76.));
    h.run_steps(40);
    assert!(
        h.query_by_label_contains("Other (").is_none(),
        "no tooltip outside the clipped page"
    );
    let scrolled = h.render().expect("offscreen wgpu render unavailable");
    scrolled
        .save(out.join("win10-performance-memory-minimum-scrolled.png"))
        .unwrap();
    // Virtual 536 - viewport 413 = 123 points of reachable overflow.
    assert_eq!(
        hex(&scrolled, 300, 329 - 123),
        "#8b12ae",
        "scroll clamps at 123"
    );
    assert_eq!(
        hex(&scrolled, 300, 380 - 123),
        "#8b12ae",
        "scrolled composition bottom"
    );
    for label in [
        "In use",
        "Cached",
        "zram · RAM compression",
        "zswap · Compressed cache",
        zswap_detail.as_str(),
    ] {
        let (clip, text) = h
            .output()
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    Some((shape.clip_rect, text))
                }
                _ => None,
            })
            .unwrap();
        // Empty row leading may extend below the clip, but the unclipped glyph bounds may not.
        assert!(
            clip.contains(text.pos)
                && clip.right() >= text.pos.x + text.galley.size().x
                && clip.contains_rect(text.visual_bounding_rect()),
            "{label} is inside the page clip"
        );
        assert!(
            ink_box(
                &scrolled,
                &[
                    text.pos.x as u32,
                    text.pos.y as u32,
                    (text.pos.x + text.galley.size().x).ceil() as u32,
                    (text.pos.y + text.galley.size().y).ceil() as u32,
                ]
            )
            .is_some(),
            "{label} has rendered ink"
        );
    }
    for label in ["Swap used", "Swap available", "Compressed", "Savings"] {
        assert!(
            !h.output().shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == label)
            }),
            "{label} moved from the statistics into the swap block"
        );
    }
    assert_eq!(hex(&scrolled, 212, 400), "#d9d9d9", "sidebar remains fixed");
    assert_eq!(
        hex(&scrolled, 300, 490),
        "#ffffff",
        "Performance footer has no separator"
    );

    h.set_size(egui::vec2(1030., 705.));
    h.remove_cursor();
    h.run_steps(4);
    let resized = h.render().expect("offscreen wgpu render unavailable");
    resized
        .save(out.join("win10-performance-memory-extras-resized.png"))
        .unwrap();
    assert_eq!(
        hex(&resized, 241, 151),
        "#8b12ae",
        "resize clamps overflow to zero"
    );
    assert!(
        h.output().shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text)
            if text.galley.job.text == "Memory"
                && text.pos + egui::vec2(0., mc_ui::win10::paint::Font::Title.cap_offset())
                    == egui::pos2(238., 103.))
        }),
        "resize restores the title's unscrolled position"
    );
    assert!(
        ink_box(&resized, &[238, 102, 340, 128]).is_some(),
        "unscrolled Memory title"
    );
    h.set_size(egui::vec2(760., 540.));
    h.run_steps(4);
    h.hover_at(egui::pos2(500., 420.));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0., -1000.),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(3);
    h.key_press(egui::Key::F1);
    h.run_steps(4);
    assert_eq!(
        h.state()
            .as_ref()
            .unwrap()
            .config()
            .performance_selected_page,
        "cpu"
    );
    h.key_press(egui::Key::F2);
    h.run_steps(4);
    assert_eq!(
        h.state()
            .as_ref()
            .unwrap()
            .config()
            .performance_selected_page,
        "memory"
    );
    let returned = h.render().expect("offscreen wgpu render unavailable");
    assert_eq!(
        hex(&returned, 300, 329),
        "#8b12ae",
        "Memory → CPU → Memory resets scroll"
    );

    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0., -1000.),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(3);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::M);
    h.run_steps(4);
    assert_eq!(h.ctx.content_rect().size(), egui::vec2(400., 380.));
    assert!(!h.output().shapes.iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == "Memory composition")
    }), "summary contains graphs without composition");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::M);
    h.run_steps(4);
    assert_eq!(h.ctx.content_rect().size(), egui::vec2(760., 540.));
    let returned = h.render().expect("offscreen wgpu render unavailable");
    assert_eq!(
        hex(&returned, 300, 329),
        "#8b12ae",
        "summary transition resets scroll"
    );
}

#[test]
fn memory_slot_diagrams_distinguish_empty_and_populated_modules() {
    check_memory_slot_module(false);
}

#[test]
fn unknown_memory_capacity_keeps_metadata_and_spd_access() {
    check_memory_slot_module(true);
}

fn check_memory_slot_module(unknown_capacity: bool) {
    let mut reading = mc_magpie::synthetic_readings(0, 1);
    reading.mem_devices[0].locator = "DIMMA1".into();
    reading.mem_devices[0].manufacturer = Some("Test memory manufacturer".into());
    reading.mem_devices[0].speed_configured = Some(!unknown_capacity);
    if unknown_capacity {
        reading.mem_devices[0].size = 0;
        reading.mem_devices[0].present = None;
    }
    reading.mem_devices[1].locator = "DIMMA2".into();
    reading.mem_devices[1].size = 0;
    reading.mem_devices[1].present = Some(false);
    reading.mem_devices[1].form_factor = "DIMM".into();
    reading.mem_info.max_devices = 2;
    let mut h = performance_harness(
        Config {
            window_width: 760,
            window_height: 540,
            performance_selected_page: "memory".into(),
            ..Default::default()
        },
        reading,
        1.,
    );
    h.hover_at(egui::pos2(300., 350.));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0., -2000.),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(3);
    // The shorter statistics leave room for the full empty-slot caption.
    for label in ["A1", "A2", "Empty", "Memory slots"] {
        assert!(
            h.output().shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text)
                    if text.galley.job.text == label
                        && shape.clip_rect.contains_rect(text.visual_bounding_rect()))
            }),
            "{label} visible"
        );
    }
    if unknown_capacity {
        assert!(h.output().shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == "Unknown" && shape.clip_rect.contains(text.pos))
        }));
    }
    let empty_slot = h
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == "A2" => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
        .unwrap();
    h.hover_at(empty_slot - egui::vec2(0., mc_ui::win10::metrics::MEMORY_SLOT_LABEL_H));
    h.run_steps(60);
    assert!(
        h.query_by_label("DIMMA2\nEmpty · DIMM\nClick to view module and read SPD")
            .is_some()
    );
    h.remove_cursor();
    h.run_steps(2);
    h.render()
        .unwrap()
        .save(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(if unknown_capacity {
                "../../target/ui-snapshots/win10-memory-slots-unknown.png"
            } else {
                "../../target/ui-snapshots/win10-memory-slots-compact.png"
            }),
        )
        .unwrap();
    let slot = h
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == "A1" => Some(text.pos),
            _ => None,
        })
        .unwrap();
    click(&mut h, slot + egui::vec2(8., 5.));
    h.run_steps(2);
    assert!(h.query_by_label("Test memory manufacturer").is_some());
    assert!(
        h.query_by_label(if unknown_capacity {
            "Speed (SMBIOS)"
        } else {
            "Configured speed (SMBIOS)"
        })
        .is_some()
    );
    assert!(h.query_by_label("Read SPD").is_none());
    h.run_steps(3);
    std::thread::sleep(std::time::Duration::from_millis(100));
    h.run_steps(3);
    assert!(
        h.query_by_label("SPD is unavailable for recorded or synthetic data.")
            .is_some()
    );
    if !unknown_capacity {
        let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
        let image = h.render().unwrap();
        image.save(out.join("win10-memory-module.png")).unwrap();
    }
}

#[test]
fn memory_current_estimate_and_maximum_are_visible_together() {
    let mut reading = mc_magpie::synthetic_readings(0, 1);
    reading.mem_info.max_devices = 1;
    reading.mem_info.estimated_rate_mts = Some(5466);
    reading.mem_devices = vec![mc_magpie::MemoryDevice {
        size: reading.mem_info.mem_total,
        ram_type: "LPDDR5".into(),
        form_factor: "Row Of Chips".into(),
        peak_rate_mts: Some(9600),
        ..Default::default()
    }];
    let mut h = performance_harness(
        Config {
            performance_selected_page: "memory".into(),
            ..Default::default()
        },
        reading,
        1.,
    );
    for label in [
        "Current speed:",
        "≈5466 MT/s",
        "Peak transfer rate:",
        "9600 MT/s",
    ] {
        assert!(h.output().shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text)
                if text.galley.job.text == label && shape.clip_rect.contains_rect(text.visual_bounding_rect()))
        }), "missing or clipped: {label}");
    }
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&out).unwrap();
    h.render()
        .unwrap()
        .save(out.join("win10-memory-dcs.png"))
        .unwrap();
}

// All seven memory facts can coexist; the bottom value must never be clipped.
#[test]
fn memory_seven_facts_never_clip_last_value_at_any_scroll() {
    for (width, height) in [(1030, 705), (760, 540)] {
        let mut reading = mc_magpie::synthetic_readings(0, 1);
        reading.mem_info.mem_total = 32 * 1024 * 1024 * 1024 - 1536 * 1024 * 1024;
        reading.mem_info.max_devices = 1;
        reading.mem_info.estimated_rate_mts = Some(5466);
        reading.mem_info.mclk_mhz = Some(1258.);
        reading.mem_devices = vec![mc_magpie::MemoryDevice {
            size: 32 * 1024 * 1024 * 1024,
            ram_type: "LPDDR5".into(),
            form_factor: "Row Of Chips".into(),
            peak_rate_mts: Some(9600),
            ..Default::default()
        }];
        let mut h = performance_harness(
            Config {
                window_width: width,
                window_height: height,
                performance_selected_page: "memory".into(),
                ..Default::default()
            },
            reading,
            1.,
        );
        h.hover_at(egui::pos2(300., 350.));
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., -2000.),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(3);
        for label in [
            "Current speed:",
            "≈5466 MT/s",
            "Peak transfer rate:",
            "9600 MT/s",
            "MCLK:",
            "1258 MHz",
            "Outside OS-managed RAM:",
            "1.50 GiB",
        ] {
            assert!(
                drawn(&h, label),
                "{width}x{height}: missing or clipped: {label}"
            );
        }
    }
}

#[test]
fn memory_facts_are_all_on_the_page_without_more_details() {
    for (width, height, name) in [(1030, 705, "default"), (760, 540, "minimum")] {
        let mut reading = mc_magpie::synthetic_readings(0, 1);
        reading.mem_info.mem_total = 31 * 1024 * 1024 * 1024;
        reading.mem_info.max_devices = reading.mem_devices.len() as u64;
        reading.mem_info.mclk_mhz = Some(1258.);
        let mut h = performance_harness(
            Config {
                window_width: width,
                window_height: height,
                performance_selected_page: "memory".into(),
                ..Default::default()
            },
            reading,
            1.,
        );
        h.hover_at(egui::pos2(300., 350.));
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., -2000.),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(3);
        h.render()
            .unwrap()
            .save(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
                "../../target/ui-snapshots/win10-memory-facts-{name}.png"
            )))
            .unwrap();
        for label in [
            "Slots used:",
            "Form factor:",
            "Type:",
            "MCLK:",
            "1258 MHz",
            "Outside OS-managed RAM:",
            "1.00 GiB",
            "Memory slots",
        ] {
            assert!(
                h.output().shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text)
                        if text.galley.job.text == label
                            && shape.clip_rect.contains_rect(text.visual_bounding_rect()))
                }),
                "{name}: missing or clipped: {label}"
            );
        }
        for label in ["More details…", "Installed:", "OS-managed RAM:"] {
            assert!(
                !h.output().shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == label)
                }),
                "{name}: {label} is not on the page"
            );
        }
    }
}

/// Two modules are reachable in the smallest window: beside the facts, or under them when the
/// labels are long.
#[test]
fn two_memory_slots_are_visible_in_the_smallest_window_in_any_language() {
    use mc_core::i18n::{LoadedLanguage, LocaleChoice};
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let locales = std::env::temp_dir().join(format!("tm-slots-{}", std::process::id()));
    for language in ["en", "de", "ru", "ja"] {
        let choice = if language == "en" {
            LocaleChoice::English
        } else {
            let dir = locales.join(language).join("LC_MESSAGES");
            std::fs::create_dir_all(&dir).unwrap();
            let compiled = std::process::Command::new("msgfmt")
                .arg("-o")
                .arg(dir.join("taskmanager.mo"))
                .arg(root.join(format!("po/{language}.po")))
                .status()
                .expect("msgfmt of GNU gettext");
            assert!(compiled.success(), "{language}");
            LocaleChoice::from_id(language)
        };
        LoadedLanguage::load(&locales, choice).activate();
        let mut reading = mc_magpie::synthetic_readings(0, 1);
        reading.mem_info.mem_total = 31 * 1024 * 1024 * 1024;
        reading.mem_info.max_devices = reading.mem_devices.len() as u64;
        reading.mem_info.mclk_mhz = Some(1258.);
        for (index, device) in reading.mem_devices.iter_mut().enumerate() {
            device.locator = format!("DIMMA{}", index + 1);
        }
        let mut h = performance_harness(
            Config {
                window_width: 760,
                window_height: 540,
                performance_selected_page: "memory".into(),
                ..Default::default()
            },
            reading,
            1.,
        );
        h.hover_at(egui::pos2(300., 350.));
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., -2000.),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(3);
        let visible = ["A1", "A2", "1.00 GiB", "1258 MHz"].map(|text| drawn(&h, text));
        assert_eq!(visible, [true, true, true, true], "{language}");
        let full_label = mc_core::i18n::i18n("Outside OS-managed RAM:");
        let label = h.output().shapes.iter().find_map(|shape| {
            let egui::Shape::Text(text) = &shape.shape else {
                return None;
            };
            let shown = text.galley.job.text.as_str();
            let matches_label = shown == full_label
                || shown
                    .strip_suffix('…')
                    .is_some_and(|prefix| !prefix.is_empty() && full_label.starts_with(prefix));
            (matches_label && shape.clip_rect.contains_rect(text.visual_bounding_rect()))
                .then(|| (shown.to_owned(), text.visual_bounding_rect().center()))
        });
        let (shown, hover) = label.expect("the reserved-memory label itself must be visible");
        if language == "en" {
            assert_eq!(shown, full_label, "the English label fits without elision");
        }
        if language == "de" {
            assert_ne!(shown, full_label, "the long German label is abbreviated");
        }
        if shown != full_label {
            // The very large synthetic wheel delta leaves egui in kinetic/
            // smoothed scrolling. Tooltips are intentionally disabled then.
            // Wait for input to settle before performing a genuine label hover.
            h.remove_cursor();
            h.run_steps(120);
            assert!(
                !h.ctx.input(|input| input.is_scrolling()),
                "{language}: wheel smoothing did not finish"
            );
            assert!(!drawn(&h, &full_label), "{language}: tooltip before hover");
            h.hover_at(hover);
            h.run_steps(90);
            assert!(
                drawn(&h, &full_label),
                "{language}: full elided label is visible on hover"
            );
        }
        LoadedLanguage::load(&locales, LocaleChoice::English).activate();
    }
    let _ = std::fs::remove_dir_all(&locales);
}

#[test]
fn memory_slots_use_free_space_right_of_metadata_at_default_width() {
    let mut reading = mc_magpie::synthetic_readings(0, 1);
    reading.mem_devices = (0..4)
        .map(|index| mc_magpie::MemoryDevice {
            locator: format!("DIMMA{}", index + 1),
            form_factor: "DIMM".into(),
            size: 8 * 1024 * 1024 * 1024,
            ..Default::default()
        })
        .collect();
    let mut h = performance_harness(
        Config {
            performance_selected_page: "memory".into(),
            ..Default::default()
        },
        reading,
        1.,
    );
    let text_position = |label: &str| {
        h.output()
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => Some(text.pos),
                _ => None,
            })
            .unwrap()
    };
    let heading = text_position("Memory slots");
    let speed = text_position("Speed:");
    assert!(
        heading.x > speed.x + 160.,
        "slots are beside metadata, not below the page"
    );
    assert!((heading.y + mc_ui::win10::metrics::MEMORY_SLOT_HEADER_H - speed.y).abs() <= 3.);
    assert!(h.query_by_label("Read SPD").is_none());
    let capacities: Vec<_> = h
        .output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == "8 GiB" => Some((
                shape.clip_rect,
                egui::Rect::from_min_size(text.pos, text.galley.size()),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(capacities.len(), 4);
    for (clip, text) in capacities {
        assert!(
            text.height() >= 14.,
            "slot capacity uses the larger body font"
        );
        assert!(
            clip.contains_rect(text),
            "capacity label must be fully visible: {text:?} clipped by {clip:?}"
        );
    }
    h.render()
        .unwrap()
        .save(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/ui-snapshots/win10-memory-slots-tall.png"),
        )
        .unwrap();
}

#[test]
fn memory_module_height_follows_last_stats_row_and_empty_slots_are_grey() {
    let mut reading = mc_magpie::synthetic_readings(0, 1);
    reading.mem_info.zram_orig_size = 512 * 1024 * 1024;
    reading.mem_info.zram_compr_size = 128 * 1024 * 1024;
    reading.mem_devices[0].form_factor = "DIMM".into();
    reading.mem_devices[1].form_factor = "DIMM".into();
    reading.mem_devices[1].size = 0;
    let mut h = performance_harness(
        Config {
            performance_selected_page: "memory".into(),
            ..Default::default()
        },
        reading,
        1.,
    );
    let at = |label: &str| {
        h.output()
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => Some(text.pos),
                _ => None,
            })
            .unwrap()
    };
    let cap = mc_ui::win10::paint::Font::Body.cap_offset();
    let top = at("In use").y + cap;
    let bottom =
        at("Committed").y + cap + 21. + 14. - mc_ui::win10::metrics::MEMORY_SLOT_FOOTER_RESERVE;
    let start = at("Memory slots").x;
    let image = h.render().unwrap();
    let m = &mc_ui::win10::metrics::MEMORY_SLOT_DRAW_W;
    let x = start + (mc_ui::win10::metrics::MEMORY_SLOT_W - *m) / 2.;
    assert_eq!(hex(&image, x as u32, top as u32), "#8b12ae");
    assert_eq!(hex(&image, x as u32, bottom as u32), "#8b12ae");
    let empty_x = x + mc_ui::win10::metrics::MEMORY_SLOT_W + mc_ui::win10::metrics::MEMORY_SLOT_GAP;
    assert_eq!(hex(&image, empty_x as u32, top as u32), "#707070");
    assert_eq!(
        hex(&image, (empty_x + 2.) as u32, (top + 2.) as u32),
        "#e1e1e1"
    );
    image
        .save(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/ui-snapshots/win10-memory-slots-compressed-tall.png"),
        )
        .unwrap();
}

/// Original consolidated-cooling design, not historical Win10 pixel measurements.
#[test]
fn performance_cooling_groups_stopped_fans_and_details() {
    use egui_kittest::kittest::NodeT;
    use mc_ui::win10::palette::COOLING_SERIES;
    let reading = mc_magpie::synthetic_readings(0, 1);
    let config = Config {
        performance_selected_page: "fan-4-1".into(),
        performance_sidebar_order: "cpu;fan-4-1;fan-1-1;memory;system".into(),
        window_width: 1200,
        window_height: 820,
        app_update_interval: 2,
        ..Default::default()
    };
    let mut h = performance_harness(config, reading, 1.);
    for _ in 0..100 {
        h.run_steps(1);
        if h.state().as_ref().unwrap().stats.readings_applied >= 3 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(h.state().as_ref().unwrap().stats.readings_applied >= 3);
    h.state_mut()
        .as_mut()
        .unwrap()
        .configure_for_test(|c| c.app_update_paused = true);
    h.run_steps(2);
    assert_eq!(
        h.state()
            .as_ref()
            .unwrap()
            .config()
            .performance_selected_page,
        "cooling",
        "legacy per-fan selection migrates to the group"
    );
    assert_eq!(
        h.output()
            .shapes
            .iter()
            .filter(|s| matches!(&s.shape,
                egui::Shape::Text(t) if t.galley.job.text == "Cooling"))
            .count(),
        2,
        "one sidebar row plus the page title"
    );
    let fans = ["CPU Fan —", "System Fan #1 —", "Fan 1 —"]
        .map(|name| h.get_by_label_contains(name).rect());
    assert!(
        fans.iter()
            .all(|card| card.width() >= 224. && card.height() == 96.)
    );
    assert!(
        h.query_by_label_contains("Pump Fan —").is_none(),
        "stopped fans start collapsed"
    );
    let sensor = h.get_by_label_contains("Tctl —").rect();
    assert_eq!(sensor.height(), 64.);
    assert!(sensor.width() >= 152.);

    let light = h.render().unwrap();
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&out).unwrap();
    light
        .save(out.join("win10-performance-cooling-light.png"))
        .unwrap();
    // The card legend and the overview line share one ink
    let legend = |image: &RgbaImage, card: egui::Rect| {
        image
            .get_pixel(card.right() as u32 - 20, card.top() as u32 + 19)
            .0[..3]
            .to_vec()
    };
    let inks: Vec<_> = fans.iter().map(|card| legend(&light, *card)).collect();
    for ink in &inks {
        let pair = COOLING_SERIES
            .iter()
            .find(|pair| pair[0].to_array()[..3] == ink[..])
            .unwrap_or_else(|| panic!("{ink:?} is not a series ink"));
        assert!(
            h.output()
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::Shape::Path(path)
                    if matches!(path.stroke.color, egui::epaint::ColorMode::Solid(c) if c == pair[0]))),
            "{ink:?} is drawn as an overview line"
        );
    }
    assert_eq!(
        inks.iter().collect::<std::collections::HashSet<_>>().len(),
        3
    );

    let stopped = h.get_by_label("Stopped (2)").rect().center();
    click(&mut h, stopped);
    h.run_steps(2);
    assert_eq!(
        h.get_by_label("Stopped (2)")
            .accesskit_node()
            .data()
            .is_expanded(),
        Some(true)
    );
    assert!(
        h.state()
            .as_ref()
            .unwrap()
            .config()
            .performance_cooling_stopped_expanded
    );
    assert_eq!(h.get_by_label_contains("Pump Fan —").rect().height(), 96.);

    let cpu = h.get_by_label_contains("CPU Fan —").rect().center();
    click(&mut h, cpu);
    h.run_steps(2);
    assert_eq!(
        h.get_by_label_contains("CPU Fan —")
            .accesskit_node()
            .data()
            .is_expanded(),
        Some(true)
    );
    assert_eq!(
        h.ctx.content_rect().size(),
        egui::vec2(1200., 820.),
        "card clicks never enter summary"
    );
    h.render()
        .unwrap()
        .save(out.join("win10-performance-cooling-expanded.png"))
        .unwrap();

    h.state_mut()
        .as_mut()
        .unwrap()
        .configure_for_test(|c| c.theme = mc_core::config::Theme::Dark);
    h.run_steps(2);
    let dark = h.render().unwrap();
    dark.save(out.join("win10-performance-cooling-dark.png"))
        .unwrap();
    let fans = ["CPU Fan —", "System Fan #1 —", "Fan 1 —"]
        .map(|name| h.get_by_label_contains(name).rect());
    // The open detail pushes later groups below the window
    for (card, light_ink) in fans
        .iter()
        .zip(&inks)
        .filter(|(card, _)| card.bottom() < 820.)
    {
        let pair = COOLING_SERIES
            .iter()
            .find(|pair| pair[0].to_array()[..3] == light_ink[..])
            .unwrap();
        assert_eq!(legend(&dark, *card), pair[1].to_array()[..3].to_vec());
    }
    drop(h);

    // The whole page at once: expanded stopped fans and a sensor's details
    let config = Config {
        performance_selected_page: "cooling".into(),
        performance_cooling_stopped_expanded: true,
        window_width: 1200,
        window_height: 1500,
        ..Default::default()
    };
    let mut h = performance_harness(config, mc_magpie::synthetic_readings(0, 1), 1.);
    h.state_mut()
        .as_mut()
        .unwrap()
        .configure_for_test(|c| c.app_update_paused = true);
    h.run_steps(2);
    assert!(
        h.query_by_label_contains("Pump Fan —").is_some(),
        "persisted expansion"
    );
    let edge = h.get_by_label_contains("edge —").rect().center();
    click(&mut h, edge);
    h.run_steps(2);
    for text in ["Critical limit:", "Current Temperature"] {
        assert!(
            h.output()
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.job.text == text)),
            "{text} in the sensor details"
        );
    }
    h.render()
        .unwrap()
        .save(out.join("win10-performance-cooling-full.png"))
        .unwrap();
}

/// Original fan glyph animation: rotors turn with RPM only while visible, enabled and live.
#[test]
fn performance_cooling_fan_glyphs_animate_only_when_useful() {
    let reading = mc_magpie::synthetic_readings(0, 1);
    let config = Config {
        performance_selected_page: "cooling".into(),
        window_width: 1200,
        window_height: 820,
        ..Default::default()
    };
    let mut h = performance_harness(config, reading.clone(), 1.);
    h.state_mut()
        .as_mut()
        .unwrap()
        .configure_for_test(|c| c.app_update_paused = false);
    let glyph = h.get_by_label_contains("CPU Fan —").rect();
    let crop = |image: &RgbaImage| {
        image::imageops::crop_imm(
            image,
            glyph.left() as u32 + 12,
            glyph.top() as u32 + 12,
            16,
            16,
        )
        .to_image()
    };
    h.run_steps(2);
    assert!(h.state().as_ref().unwrap().fans_animating());
    let before = crop(&h.render().unwrap());
    std::thread::sleep(std::time::Duration::from_millis(120));
    h.run_steps(3);
    let after = crop(&h.render().unwrap());
    assert_ne!(before, after, "the rotor turned");
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-snapshots");
    std::fs::create_dir_all(&out).unwrap();
    for (name, image) in [("a", &before), ("b", &after)] {
        image::imageops::resize(image, 128, 128, image::imageops::FilterType::Nearest)
            .save(out.join(format!("win10-performance-cooling-rotor-{name}.png")))
            .unwrap();
    }
    // The frame stays pixel-exact while the rotor turns
    for (x, y) in [(0, 5), (15, 9), (7, 0), (8, 15)] {
        assert_eq!(before.get_pixel(x, y), after.get_pixel(x, y));
    }

    // Disabled: static glyph, no animation frames
    h.state_mut()
        .as_mut()
        .unwrap()
        .configure_for_test(|c| c.performance_animate_fans = false);
    h.run_steps(2);
    assert!(!h.state().as_ref().unwrap().fans_animating());
    let static_glyph = crop(&h.render().unwrap());

    // Paused updates: rotors come to rest on the static glyph, then stop requesting frames
    h.state_mut().as_mut().unwrap().configure_for_test(|c| {
        c.performance_animate_fans = true;
        c.app_update_paused = true;
    });
    for _ in 0..200 {
        h.run_steps(1);
        if !h.state().as_ref().unwrap().fans_animating() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!h.state().as_ref().unwrap().fans_animating());
    assert_eq!(crop(&h.render().unwrap()), static_glyph);
    drop(h);

    // Another device: the sidebar glyph animates while visible, the stopped one does not
    let config = Config {
        performance_selected_page: "cpu".into(),
        window_width: 1200,
        window_height: 820,
        ..Default::default()
    };
    let mut h = performance_harness(config, reading.clone(), 1.);
    h.run_steps(2);
    assert!(
        h.state().as_ref().unwrap().fans_animating(),
        "sidebar glyph"
    );
    let mut stopped = reading;
    for fan in &mut stopped.fans {
        fan.rpm = 0;
    }
    let config = Config {
        performance_selected_page: "cooling".into(),
        ..Default::default()
    };
    let mut h = performance_harness(config, stopped, 1.);
    h.run_steps(2);
    assert!(
        !h.state().as_ref().unwrap().fans_animating(),
        "stopped fans need no frames"
    );
}

/// Ctrl+- can reach 50% effective scale (egui defaults down to 20%). At that
/// scale the whole-pixel cgroup blocks are taller than their 8px box; use the
/// pre-PR generic icon rather than painting outside it.
#[test]
fn tiny_cgroup_glyph_matches_the_direct_fallback() {
    for ppp in [0.2, 0.5, 0.75] {
        let mut harness = Harness::builder()
            .with_size(egui::vec2(100., 40.))
            .with_pixels_per_point(ppp)
            .wgpu()
            .build_ui(|ui| {
                ui.painter()
                    .rect_filled(ui.max_rect().expand(20.), 0., egui::Color32::WHITE);
                let first = egui::Rect::from_min_size(egui::pos2(10., 10.), egui::Vec2::splat(16.));
                let second = first.translate(egui::vec2(40., 0.));
                mc_ui::win10::processes::cgroup_glyph(ui.painter(), first);
                mc_ui::win10::processes::process_glyph(ui.painter(), second);
            });
        harness.run_steps(2);
        let image = harness.render().expect("offscreen WGPU available");
        let delta = (40. * ppp).round() as u32;
        // The two glyphs are separated by an integer number of physical pixels at every
        // sampled scale, so equal fallback paint is bitwise identical including clipping.
        let mut ink = 0;
        for y in 0..image.height() {
            for x in 0..delta {
                let first = image.get_pixel(x, y);
                assert_eq!(
                    first,
                    image.get_pixel(x + delta, y),
                    "{ppp}x: mismatch at {x},{y}"
                );
                ink += usize::from(first.0 != [255; 4]);
            }
        }
        assert!(ink > 0, "fallback must be visible at {ppp}x");
    }
}

/// The chip looks the same from every side in the rendered pixels, not only in its geometry.
#[test]
fn kernel_glyph_is_rendered_symmetric() {
    for ppp in [1., 1.25, 1.5, 1.75, 2.] {
        for top in [6., 7.4] {
            let mut harness = Harness::builder()
                .with_size(egui::vec2(32., 32.))
                .with_pixels_per_point(ppp)
                .wgpu()
                .build_ui(|ui| {
                    let rect =
                        egui::Rect::from_min_size(egui::pos2(6., top), egui::Vec2::splat(16.));
                    ui.painter()
                        .rect_filled(ui.max_rect().expand(20.), 0., egui::Color32::WHITE);
                    mc_ui::win10::processes::kernel_glyph(
                        ui.painter(),
                        rect,
                        mc_ui::win10::palette::KERNEL_BORDER,
                    );
                });
            harness.run_steps(2);
            let image = harness.render().expect("offscreen wgpu render unavailable");
            let ink: Vec<(u32, u32)> = image
                .enumerate_pixels()
                .filter(|(_, _, pixel)| pixel.0 != [255; 4])
                .map(|(x, y, _)| (x, y))
                .collect();
            let left = ink.iter().map(|p| p.0).min().unwrap();
            let right = ink.iter().map(|p| p.0).max().unwrap();
            let top_edge = ink.iter().map(|p| p.1).min().unwrap();
            let bottom = ink.iter().map(|p| p.1).max().unwrap();
            let size = right - left;
            assert_eq!(size, bottom - top_edge, "{ppp}: square");
            let at = |x: u32, y: u32| image.get_pixel(left + x, top_edge + y);
            for y in 0..=size {
                for x in 0..=size {
                    assert_eq!(at(x, y), at(y, x), "{ppp} {top}: {x} {y}");
                    assert_eq!(at(x, y), at(size - x, y), "{ppp} {top}: {x} {y}");
                }
            }
        }
    }
}

/// Follows the menu of a service's control group to the Services tab and back.
#[test]
fn a_service_and_its_control_group_lead_to_each_other() {
    let mut readings = mc_magpie::synthetic_readings(0, 12);
    for path in readings.process_cgroups.values_mut() {
        *path = "/sshd.service".into();
    }
    let config = Config {
        apps_page_expanded: "cgroups/hlocal;!apps;!processes".into(),
        ..Default::default()
    };
    let mut h = page_harness("apps-page", config, readings, 1.);
    h.run_steps(4);
    let text_at = |h: &Harness<Option<App>>, text: &str| {
        h.output()
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.job.text == text => Some(t.pos),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{text} is not shown"))
            + egui::vec2(6., 6.)
    };
    let choose = |h: &mut Harness<Option<App>>, item: &str| {
        for (text, button) in [
            ("sshd.service", egui::PointerButton::Secondary),
            (item, egui::PointerButton::Primary),
        ] {
            let at = text_at(h, text);
            h.event(egui::Event::PointerMoved(at));
            h.run_steps(1);
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton {
                    pos: at,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
                h.run_steps(1);
            }
            h.run_steps(3);
        }
    };
    choose(&mut h, "Go to service");
    let app = h.state().as_ref().unwrap();
    assert_eq!(
        app.selected_service_for_test(),
        Some("system/s1".to_owned())
    );
    choose(&mut h, "Go to processes");
    let app = h.state().as_ref().unwrap();
    assert_eq!(
        app.selected_process_row_for_test(),
        Some(("cgroups/hlocal/csshd.service".to_owned(), true))
    );
}

/// The actual process-properties route uses the large service-group gear, not a
/// parallel test-only glyph. The icon must stay present and the dialog reachable.
#[test]
fn service_group_properties_48px_gear_is_visible() {
    let mut optimized = 0;
    for ppp in [1., 1.25, 1.5, 2.] {
        for theme in [mc_core::config::Theme::Light, mc_core::config::Theme::Dark] {
            let mut readings = mc_magpie::synthetic_readings(0, 12);
            for path in readings.process_cgroups.values_mut() {
                *path = "/sshd.service".into();
            }
            let config = Config {
                window_width: 760,
                window_height: 540,
                theme,
                apps_page_expanded: "cgroups/hlocal;!apps;!processes".into(),
                ..Default::default()
            };
            let mut h = page_harness("apps-page", config, readings, ppp);
            h.run_steps(5);
            h.state_mut().as_mut().unwrap().open_dialog_for_test(Some(
                mc_ui::cx::Dialog::ProcessDetails("cgroups/hlocal/csshd.service".into()),
            ));
            h.run_steps(30);
            let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(760., 540.));
            assert!(viewport.contains_rect(h.get_by_label("Control group").rect()));
            let frame = h.render().expect("offscreen WGPU available");
            assert!(frame.width() > 0 && frame.height() > 0);
            let atlas_id = h
                .ctx
                .tex_manager()
                .read()
                .allocated()
                .find_map(|(id, meta)| (meta.name == "service-glyphs").then_some(*id));
            let found = h.output().shapes.iter().any(|s| match &s.shape {
                egui::Shape::Mesh(m) if Some(m.texture_id) == atlas_id && m.vertices.len() == 4 => {
                    let bounds = m.vertices.iter().fold(egui::Rect::NOTHING, |r, v| {
                        let mut r = r;
                        r.extend_with(v.pos);
                        r
                    });
                    bounds.width() > 30.
                        && bounds.width() < 60.
                        && bounds.height() > 30.
                        && bounds.height() < 60.
                }
                _ => false,
            });
            optimized += usize::from(found);
        }
    }
    assert!(
        optimized > 0,
        "48px path never used the atlas in an actual properties dialog"
    );
}

/// A double click on a value opens the branch down to the process that uses the most of it.
#[test]
fn double_click_on_a_value_leads_to_its_largest_user() {
    let mut readings = mc_magpie::synthetic_readings(0, 60);
    let heavy = *readings.running_processes.keys().max().unwrap();
    let stats = &mut readings
        .running_processes
        .get_mut(&heavy)
        .unwrap()
        .usage_stats;
    stats.memory_usage = 8 << 30;
    let config = Config {
        apps_page_expanded: "!apps;!cgroups".into(),
        ..Default::default()
    };
    let double_click = |h: &mut Harness<Option<App>>, x: f32| {
        let y = h
            .output()
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.job.text == "systemd" => Some(t.pos.y + 6.),
                _ => None,
            })
            .expect("the root of the processes is shown");
        let pos = egui::pos2(x, y);
        h.event(egui::Event::PointerMoved(pos));
        for pressed in [true, false, true, false] {
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            h.run_steps(1);
        }
        // Long enough for the next click not to count as the third
        h.run_steps(60);
        let app = h.state().as_ref().unwrap();
        app.selected_process_row_for_test().unwrap()
    };
    let mut h = page_harness("apps-page", config, readings, 1.);
    h.run_steps(4);
    let (key, expanded) = double_click(&mut h, 150.);
    assert_eq!((key.as_str(), expanded), ("processes/hlocal/p1", true));
    let (key, expanded) = double_click(&mut h, 150.);
    assert_eq!((key.as_str(), expanded), ("processes/hlocal/p1", false));
    // The second column of values, Memory (Name=234, CPU=72).
    let (key, _) = double_click(&mut h, 340.);
    assert!(key.ends_with(&format!("/p{heavy}")), "{key}");
}
