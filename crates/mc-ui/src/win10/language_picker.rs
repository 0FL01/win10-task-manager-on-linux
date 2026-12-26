/* crates/mc-ui/src/win10/language_picker.rs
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

//! Win32-style language chooser (own design). The selection and catalog worker stay
//! in App; this module owns only the sizing, searchable rows and modal controls.

use egui::{
    Align, Button, Context, Frame, Id, Layout, Modal, ModalResponse, RichText, ScrollArea, Stroke,
    TextStyle, Ui, Vec2,
};
use mc_core::i18n::{LANGUAGES, LocaleChoice, i18n};

use super::{fonts::Fonts, metrics as m, palette as pal};

pub(crate) struct PickerResult {
    pub chosen: Option<LocaleChoice>,
    pub close: bool,
    #[cfg(test)]
    geometry: PickerGeometry,
}

#[cfg(test)]
struct PickerGeometry {
    search: egui::Rect,
    list: egui::Rect,
    scroll: egui::Rect,
    rows: Vec<(LocaleChoice, egui::Response)>,
    notice: Option<egui::Rect>,
    close: egui::Rect,
}

/// Reserve the footer and at least one row before allowing a long warning to consume
/// the remaining height. With no warning, show whole standard-height rows at rest.
fn list_and_notice_height(room: f32, notice: f32) -> (f32, f32) {
    // The list has a one-point border, inside the content width/height.
    let room = (room - 2.).max(0.);
    let notice_height = notice
        .min(m::LANGUAGE_NOTICE_MAX_H)
        .min((room - m::LANGUAGE_ROW_H - m::LANGUAGE_DIALOG_GAP).max(0.));
    let list_room = room
        - if notice_height > 0. {
            notice_height + m::LANGUAGE_DIALOG_GAP
        } else {
            0.
        };
    let list_height = list_room.min(m::LANGUAGE_ROW_H * m::LANGUAGE_LIST_ROWS);
    let list_height = if list_height >= m::LANGUAGE_ROW_H {
        (list_height / m::LANGUAGE_ROW_H).floor() * m::LANGUAGE_ROW_H
    } else {
        list_height.max(0.)
    };
    (list_height, notice_height)
}

fn row(
    ui: &mut Ui,
    choice: LocaleChoice,
    label: RichText,
    selected: LocaleChoice,
    enabled: bool,
) -> egui::Response {
    // The scroll content has a fixed available width after reserving the nonfloating
    // scrollbar. The entire row is a standard focusable button, not just its text.
    let width = ui.available_width();
    ui.push_id(choice.id(), |ui| {
        // with_layout would center a row in *all* remaining vertical scroll space.
        // Allocate exactly one row's initial height, growing only for wrapped labels.
        ui.allocate_ui_with_layout(
            Vec2::new(width, m::LANGUAGE_ROW_H),
            Layout::left_to_right(Align::Center).with_main_align(Align::Min),
            |ui| {
                ui.add_enabled(
                    enabled,
                    Button::selectable(choice == selected, label)
                        .min_size(Vec2::new(width, m::LANGUAGE_ROW_H))
                        .wrap(),
                )
            },
        )
        .inner
    })
    .inner
}

pub(crate) fn show(
    ctx: &Context,
    search: &mut String,
    fonts: &Fonts,
    selected: LocaleChoice,
    installing_fonts: bool,
    notices: &[String],
) -> ModalResponse<PickerResult> {
    let frame = Frame::window(&ctx.style_of(ctx.theme())).inner_margin(m::LANGUAGE_DIALOG_PAD);
    let space = ctx.content_rect().size()
        - frame.total_margin().sum()
        - Vec2::splat(2. * m::LANGUAGE_DIALOG_GUTTER);
    let width = m::LANGUAGE_DIALOG_W.min(space.x.max(1.));
    Modal::new(Id::new("taskmanager-language"))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = m::LANGUAGE_DIALOG_GAP;
            let top = ui.cursor().top();
            ui.heading(i18n("Language"));
            let edit = ui.add(
                egui::TextEdit::singleline(search)
                    .id(Id::new("language-search"))
                    .hint_text(i18n("Search languages"))
                    .desired_width(f32::INFINITY),
            );
            let query = search.trim().to_lowercase();
            // Count the actual header/search, then reserve the separator and button.
            // A capped, scrollable notice cannot push these controls off the viewport.
            let close_height = m::LANGUAGE_CLOSE_H.max(ui.spacing().interact_size.y);
            let room = (space.y
                - (ui.cursor().top() - top)
                - close_height
                - 1.
                - 2. * m::LANGUAGE_DIALOG_GAP)
                .max(0.);
            let notice_height = if notices.is_empty() {
                0.
            } else {
                let font_id = TextStyle::Body.resolve(ui.style());
                let color = ui.visuals().text_color();
                notices
                    .iter()
                    .map(|message| {
                        ui.fonts_mut(|f| {
                            f.layout(message.clone(), font_id.clone(), color, width)
                                .size()
                                .y
                        })
                    })
                    .sum::<f32>()
                    + m::LANGUAGE_DIALOG_GAP * (notices.len() - 1) as f32
            };
            let (list_height, notice_height) = list_and_notice_height(room, notice_height);
            let mut chosen = None;
            #[cfg(test)]
            let mut rows = Vec::new();
            let list = Frame::new()
                .fill(pal::resolve(ctx, pal::WHITE))
                .stroke(Stroke::new(1., pal::resolve(ctx, pal::LIST_FRAME)))
                .show(ui, |ui| {
                    // A solid track always reserves the same right-hand gutter (even
                    // for zero/one result), so filtering cannot shift the list or footer.
                    ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                    ui.spacing_mut().scroll.bar_width = m::SCROLLBAR_W;
                    ui.spacing_mut().scroll.handle_min_length = m::SCROLL_THUMB_MIN;
                    ui.spacing_mut().scroll.bar_inner_margin = 0.;
                    // The project's normal input fill equals the list background.
                    // Give this solid scrollbar the Win32 track and thumb roles,
                    // rather than inheriting an invisible handle-on-track color.
                    let visuals = ui.visuals_mut();
                    visuals.extreme_bg_color = pal::resolve(ctx, pal::SCROLL_TRACK);
                    visuals.widgets.inactive.bg_fill = pal::resolve(ctx, pal::SCROLL_THUMB);
                    visuals.widgets.hovered.bg_fill = pal::resolve(ctx, pal::SCROLL_THUMB_HOVER);
                    visuals.widgets.active.bg_fill = pal::resolve(ctx, pal::SCROLL_THUMB_HOVER);
                    let mut area = ScrollArea::vertical()
                        .id_salt("language-list")
                        .max_height(list_height)
                        .min_scrolled_height(list_height)
                        .auto_shrink([false, false])
                        .scroll_bar_visibility(
                            egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                        );
                    if edit.changed() {
                        area = area.vertical_scroll_offset(0.);
                    }
                    area.show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 0.;
                        ui.spacing_mut().button_padding = egui::vec2(8., 2.);
                        ui.visuals_mut().selection.bg_fill = pal::resolve(ctx, pal::SELECTION);
                        ui.visuals_mut().selection.stroke.color = pal::resolve(ctx, pal::TEXT);
                        let mut item = |choice: LocaleChoice, title: &str, english: &str| {
                            let id = choice.id();
                            if !query.is_empty()
                                && !title.to_lowercase().contains(&query)
                                && !english.to_lowercase().contains(&query)
                                && !id.to_lowercase().contains(&query)
                            {
                                return;
                            }
                            let label = match choice {
                                LocaleChoice::Language(id) => {
                                    fonts.picker_label(id, title, english)
                                }
                                _ => RichText::new(title),
                            };
                            let response = row(ui, choice, label, selected, !installing_fonts);
                            if response.clicked() {
                                chosen = Some(choice);
                            }
                            #[cfg(test)]
                            rows.push((choice, response));
                        };
                        item(
                            LocaleChoice::System,
                            &i18n("System default"),
                            "System default",
                        );
                        item(LocaleChoice::English, "English", "English");
                        for &(id, native, english) in LANGUAGES {
                            item(LocaleChoice::Language(id), native, english);
                        }
                    })
                });
            #[cfg(test)]
            let mut notice_rect = None;
            if notice_height > 0. {
                let notice = ScrollArea::vertical()
                    .id_salt("language-notice")
                    .auto_shrink([false, true])
                    .max_height(notice_height)
                    .min_scrolled_height(notice_height)
                    .show(ui, |ui| {
                        for message in notices {
                            ui.add(egui::Label::new(message).wrap().selectable(false));
                        }
                    });
                #[cfg(test)]
                {
                    notice_rect = Some(notice.inner_rect);
                }
                #[cfg(not(test))]
                let _ = notice;
            }
            #[cfg(not(test))]
            let _ = list;
            ui.add(egui::Separator::default().spacing(1.));
            let close = ui
                .allocate_ui_with_layout(
                    egui::vec2(width, close_height),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        ui.add(
                            Button::new(i18n("Close"))
                                .min_size(egui::vec2(m::LANGUAGE_CLOSE_W, close_height)),
                        )
                    },
                )
                .inner;
            PickerResult {
                chosen,
                close: close.clicked(),
                #[cfg(test)]
                geometry: PickerGeometry {
                    search: edit.rect,
                    list: list.response.rect,
                    scroll: list.inner.inner_rect,
                    rows,
                    notice: notice_rect,
                    close: close.rect,
                },
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers, PointerButton, RawInput, Rect, Theme, pos2};

    fn context(theme: Theme) -> (Context, Fonts) {
        let ctx = Context::default();
        super::super::style::install(&ctx);
        ctx.set_theme(theme);
        let fonts = Fonts::default();
        ctx.set_fonts(fonts.definitions());
        (ctx, fonts)
    }

    fn pass(
        ctx: &Context,
        fonts: &Fonts,
        size: [f32; 2],
        query: &mut String,
        disabled: bool,
        notices: &[String],
        events: Vec<Event>,
    ) -> (PickerResult, bool) {
        let mut result = None;
        let mut output = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size.into())),
                events,
                ..Default::default()
            },
            |ui| {
                let response = show(
                    ui.ctx(),
                    query,
                    fonts,
                    LocaleChoice::English,
                    disabled,
                    notices,
                );
                let should_close = response.should_close();
                result = Some((response.inner, should_close));
            },
        );
        output.textures_delta.clear();
        result.unwrap()
    }

    fn settle(
        ctx: &Context,
        fonts: &Fonts,
        size: [f32; 2],
        query: &mut String,
        notices: &[String],
    ) -> PickerGeometry {
        for _ in 0..3 {
            pass(ctx, fonts, size, query, false, notices, vec![]);
        }
        pass(ctx, fonts, size, query, false, notices, vec![])
            .0
            .geometry
    }

    fn aligned(a: f32, b: f32) {
        assert!((a - b).abs() <= 1.5, "unaligned {a} versus {b}");
    }

    #[test]
    fn language_picker_full_width_rows_and_filter_keep_modal_geometry() {
        for theme in [Theme::Light, Theme::Dark] {
            let (ctx, fonts) = context(theme);
            let mut query = String::new();
            let full = settle(&ctx, &fonts, [760., 540.], &mut query, &[]);
            assert_eq!(full.rows.len(), LANGUAGES.len() + 2);
            eprintln!(
                "{theme:?}: full search={:?} list={:?} scroll={:?} close={:?} first={:?} second={:?}",
                full.search,
                full.list,
                full.scroll,
                full.close,
                full.rows[0].1.rect,
                full.rows[1].1.rect
            );
            aligned(full.search.left(), full.list.left());
            aligned(full.search.right(), full.list.right());
            aligned(full.close.right(), full.list.right());
            aligned(
                full.list.height(),
                m::LANGUAGE_ROW_H * m::LANGUAGE_LIST_ROWS + 2.,
            );
            aligned(full.list.right() - full.scroll.right(), m::SCROLLBAR_W + 1.);
            assert!(full.search.bottom() < full.list.top());
            assert!(full.list.bottom() < full.close.top());
            aligned(full.rows[0].1.rect.top(), full.scroll.top());
            for (_, row) in &full.rows {
                aligned(row.rect.left(), full.scroll.left());
                aligned(row.rect.right(), full.scroll.right());
                assert!(row.rect.height() >= m::LANGUAGE_ROW_H);
            }
            for rows in full.rows.windows(2) {
                aligned(rows[0].1.rect.bottom(), rows[1].1.rect.top());
            }
            for (filter, count) in [
                ("Japanese", 1),
                ("xyz-no-such-language", 0),
                ("", LANGUAGES.len() + 2),
            ] {
                query = filter.to_owned();
                let filtered = settle(&ctx, &fonts, [760., 540.], &mut query, &[]);
                assert_eq!(filtered.rows.len(), count, "{filter}");
                eprintln!(
                    "filter={filter}: search={:?} list={:?} close={:?}",
                    filtered.search, filtered.list, filtered.close
                );
                for (a, b) in [
                    (filtered.search, full.search),
                    (filtered.list, full.list),
                    (filtered.close, full.close),
                ] {
                    aligned(a.left(), b.left());
                    aligned(a.right(), b.right());
                    aligned(a.top(), b.top());
                    aligned(a.bottom(), b.bottom());
                }
            }
        }
    }

    #[test]
    fn language_picker_keeps_controls_visible_with_wrapped_notices_on_compact_viewport() {
        let notices = vec![
            "A translated warning that is deliberately long to exercise wrapping in the small viewport. ".repeat(3),
            "A font for the selected language was not found. Some characters may be missing.".to_owned(),
        ];
        for theme in [Theme::Light, Theme::Dark] {
            let (ctx, fonts) = context(theme);
            let size = [300., 240.];
            let mut query = String::new();
            let geometry = settle(&ctx, &fonts, size, &mut query, &notices);
            let screen = Rect::from_min_size(egui::Pos2::ZERO, size.into());
            for rect in [
                geometry.search,
                geometry.list,
                geometry.notice.expect("notice remains accessible"),
                geometry.close,
            ] {
                assert!(screen.contains_rect(rect), "{rect:?} outside {screen:?}");
            }
            assert!(geometry.list.height() >= m::LANGUAGE_ROW_H);
            assert!(geometry.notice.unwrap().bottom() < geometry.close.top());
            assert!(geometry.list.bottom() < geometry.notice.unwrap().top());
            assert!(geometry.search.bottom() < geometry.list.top());
            aligned(geometry.search.left(), geometry.list.left());
            aligned(geometry.search.right(), geometry.list.right());
            for (_, row) in geometry.rows {
                assert!(row.rect.right() <= geometry.scroll.right() + 1.5);
            }
        }
    }

    #[test]
    fn language_picker_paints_left_aligned_labels_and_contrasting_scroll_thumb() {
        fn text_x(shape: &egui::Shape, label: &str) -> Option<f32> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == label => Some(text.pos.x),
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| text_x(shape, label)),
                _ => None,
            }
        }
        fn gutter_fill(shape: &egui::Shape, color: egui::Color32, gutter: Rect) -> bool {
            match shape {
                egui::Shape::Rect(rect) => {
                    rect.fill == color
                        && gutter.expand(1.).contains_rect(rect.rect)
                        && rect.rect.width() >= m::SCROLLBAR_W - 1.
                        && rect.rect.height() > 5.
                }
                egui::Shape::Vec(shapes) => {
                    shapes.iter().any(|shape| gutter_fill(shape, color, gutter))
                }
                _ => false,
            }
        }
        for theme in [Theme::Light, Theme::Dark] {
            let (ctx, fonts) = context(theme);
            let mut query = String::new();
            // Let the modal opening opacity reach one in the synthetic frame clock.
            // Comparing premultiplied colors during the fade would be a false failure.
            for _ in 0..18 {
                pass(&ctx, &fonts, [760., 540.], &mut query, false, &[], vec![]);
            }
            let mut geometry = None;
            let mut output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760., 540.),
                    )),
                    ..Default::default()
                },
                |ui| {
                    geometry = Some(
                        show(
                            ui.ctx(),
                            &mut query,
                            &fonts,
                            LocaleChoice::English,
                            false,
                            &[],
                        )
                        .inner
                        .geometry,
                    );
                },
            );
            output.textures_delta.clear();
            let geometry = geometry.unwrap();
            let english = geometry
                .rows
                .iter()
                .find(|(choice, _)| *choice == LocaleChoice::English)
                .unwrap();
            let x = output
                .shapes
                .iter()
                .find_map(|shape| text_x(&shape.shape, "English"))
                .expect("English label painted");
            assert!(
                x > english.1.rect.left() && x < english.1.rect.left() + 16.,
                "label centered instead of left aligned: {x} {:?}",
                english.1.rect
            );
            let gutter = Rect::from_min_max(
                egui::pos2(geometry.scroll.right(), geometry.scroll.top()),
                egui::pos2(geometry.list.right() - 1., geometry.scroll.bottom()),
            );
            for color in [pal::SCROLL_TRACK, pal::SCROLL_THUMB] {
                assert!(
                    output.shapes.iter().any(|shape| gutter_fill(
                        &shape.shape,
                        pal::resolve(&ctx, color),
                        gutter
                    )),
                    "scrollbar color {color:?} not painted in {theme:?}"
                );
            }
        }
    }

    #[test]
    fn narrow_picker_row_wraps_the_whole_label_without_horizontal_overflow() {
        let (ctx, _) = context(Theme::Dark);
        let mut measured = None;
        let mut output = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(180., 240.),
                )),
                ..Default::default()
            },
            |ui| {
                ui.set_width(160.);
                let response = row(
                    ui,
                    LocaleChoice::Language("pt_BR"),
                    RichText::new("Português (Brasil) (Brazilian Portuguese)"),
                    LocaleChoice::English,
                    true,
                );
                measured = Some(response.rect);
            },
        );
        output.textures_delta.clear();
        let rect = measured.unwrap();
        aligned(rect.width(), 160.);
        assert!(
            rect.height() > m::LANGUAGE_ROW_H,
            "label did not wrap: {rect:?}"
        );
    }

    fn pointer(pos: egui::Pos2, pressed: bool) -> Vec<Event> {
        vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]
    }

    #[test]
    fn language_picker_row_right_edge_click_and_keyboard_use_same_selection() {
        let (ctx, fonts) = context(Theme::Dark);
        let size = [760., 540.];
        let mut query = "Japanese".to_owned();
        let geometry = settle(&ctx, &fonts, size, &mut query, &[]);
        assert_eq!(geometry.rows.len(), 1);
        let (choice, row) = &geometry.rows[0];
        let expected = LocaleChoice::Language("ja");
        assert_eq!(*choice, expected);
        let pos = pos2(row.rect.right() - 8., row.rect.center().y);
        assert!(pos.x > row.rect.center().x);
        pass(
            &ctx,
            &fonts,
            size,
            &mut query,
            false,
            &[],
            pointer(pos, true),
        );
        let clicked = pass(
            &ctx,
            &fonts,
            size,
            &mut query,
            false,
            &[],
            pointer(pos, false),
        )
        .0;
        assert_eq!(clicked.chosen, Some(expected));

        pass(
            &ctx,
            &fonts,
            size,
            &mut query,
            true,
            &[],
            pointer(pos, true),
        );
        let clicked = pass(
            &ctx,
            &fonts,
            size,
            &mut query,
            true,
            &[],
            pointer(pos, false),
        )
        .0;
        assert_eq!(clicked.chosen, None);

        let geometry = settle(&ctx, &fonts, size, &mut query, &[]);
        ctx.memory_mut(|mem| mem.request_focus(geometry.rows[0].1.id));
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let clicked = pass(
            &ctx,
            &fonts,
            size,
            &mut query,
            false,
            &[],
            vec![key(Key::Enter)],
        )
        .0;
        assert_eq!(clicked.chosen, Some(expected));
        let (_, close) = pass(
            &ctx,
            &fonts,
            size,
            &mut query,
            false,
            &[],
            vec![key(Key::Escape)],
        );
        assert!(close);
    }
}
