/* crates/mc-ui/src/win10/dialog.rs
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

//! Win32-style building blocks of dialogs (own design).

use egui::emath::GuiRounding as _;
use egui::{
    Align, Align2, Context, Frame, Id, Layout, Margin, Response, RichText, Sense, Stroke, Ui, Vec2,
    pos2,
};

use super::glyphs::{self, Glyph};
use super::{metrics as m, palette as pal};

/// Where the user has dragged a dialog, as shifts from the centre.
#[derive(Debug, Clone, Copy, Default)]
struct Shift {
    now: Vec2,
    at_drag_start: Vec2,
    /// Pass that last showed the dialog; after a gap it was reopened and starts centred.
    pass: u64,
}

/// Dialog with the title bar of the main window and a row of `buttons`, which are added from
/// right to left, all on white. It opens centred and is dragged by the title bar inside the
/// main window. Returns `false` once the user closes it.
pub fn window(
    ctx: &Context,
    id: Id,
    title: &str,
    content: impl FnOnce(&mut Ui),
    buttons: impl FnOnce(&mut Ui),
) -> bool {
    let width = m::DIALOG_W;
    let style = ctx.global_style();
    let mut open = true;
    let shift_id = id.with("shift");
    let pass = ctx.cumulative_pass_nr();
    let mut shift = ctx
        .data(|data| data.get_temp::<Shift>(shift_id))
        .filter(|shift| shift.pass + 1 >= pass)
        .unwrap_or_default();
    shift.pass = pass;
    let shown = egui::Window::new(title)
        .id(id)
        .title_bar(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, shift.now)
        .fixed_size([width, 0.])
        .frame(
            Frame::window(&style)
                .fill(pal::resolve(ctx, pal::WHITE))
                .inner_margin(Margin::ZERO),
        )
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            let bar = Vec2::new(width, m::TITLE_BOTTOM + 1.);
            let (rect, title_bar) = ui.allocate_exact_size(bar, Sense::drag());
            if title_bar.drag_started() {
                shift.at_drag_start = shift.now;
            }
            if let Some(delta) = title_bar.total_drag_delta() {
                shift.now = shift.at_drag_start + delta;
            }
            open = !super::chrome::dialog_title_bar(ui, rect, title);
            Frame::new()
                .inner_margin(Margin::symmetric(11, 14))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = style.spacing.item_spacing;
                    ui.set_width(ui.available_width());
                    content(ui);
                });
            ui.allocate_ui_with_layout(
                Vec2::new(width, m::DIALOG_BUTTONS_H),
                Layout::right_to_left(Align::Center),
                |ui| {
                    ui.add_space(m::DIALOG_BUTTONS_RIGHT);
                    ui.spacing_mut().item_spacing.x = m::DIALOG_BUTTONS_GAP;
                    let normal = &mut ui.visuals_mut().widgets.inactive;
                    normal.weak_bg_fill = pal::resolve(ctx, pal::WHITE);
                    normal.bg_stroke.color = pal::resolve(ctx, pal::DIALOG_BUTTON_BORDER);
                    buttons(ui);
                },
            );
        });
    if let Some(shown) = shown {
        let room = (ctx.content_rect().size() - shown.response.rect.size()) / 2.;
        let room = room.max(Vec2::ZERO);
        shift.now = shift.now.clamp(-room, room).round();
    }
    ctx.data_mut(|data| data.insert_temp(shift_id, shift));
    open
}

/// Button of the bottom row; the default one, pressed by Enter, has a blue border.
pub fn button(ui: &mut Ui, label: &str, enabled: bool, default: bool) -> Response {
    let mut button = egui::Button::new(label).min_size(m::DIALOG_BUTTON);
    if enabled && default {
        let blue = pal::resolve(ui.ctx(), pal::BUTTON_HOVER_BORDER);
        button = button.stroke(Stroke::new(1., blue));
    }
    ui.add_enabled(enabled, button)
}

/// Single-line text field over the available width, with a blue border while it has focus.
pub fn text_field(ui: &mut Ui, text: &mut String) -> Response {
    let response = ui.add(egui::TextEdit::singleline(text).desired_width(f32::INFINITY));
    let rect = response.rect.round_ui();
    let border = if response.has_focus() {
        pal::BUTTON_HOVER_BORDER
    } else {
        pal::BUTTON_BORDER
    };
    super::paint::outline(
        ui.painter(),
        rect.left(),
        rect.top(),
        rect.right() - 1.,
        rect.bottom() - 1.,
        border,
    );
    response
}

/// Secondary (grey) text.
pub fn caption(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.add(
        egui::Label::new(RichText::new(text.into()).color(pal::resolve(ui.ctx(), pal::LABEL)))
            .selectable(false),
    )
}

/// Line between groups of a dialog, over the available width.
pub fn separator(ui: &mut Ui) {
    let size = Vec2::new(ui.available_width(), m::DIALOG_SEPARATOR_H);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let y = rect.center().y.floor();
    super::paint::hline(
        ui.painter(),
        rect.left().round(),
        rect.right().round() - 1.,
        y,
        pal::HEADER_SEPARATOR_FLAT,
    );
}

/// Width [`property`] needs for `label`.
pub fn label_width(ui: &Ui, label: &str) -> f32 {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, pal::LABEL);
    galley.size().x.ceil()
}

/// Row of a grey label and its value, which a click copies. A long value wraps, a very long
/// one scrolls.
pub fn property(ui: &mut Ui, label_width: f32, label: &str, value: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().interact_size.y = 0.;
        ui.spacing_mut().item_spacing.x = 0.;
        let left = ui.cursor().left();
        caption(ui, label);
        ui.add_space(left + label_width + m::DIALOG_LABEL_GAP - ui.cursor().left());
        egui::ScrollArea::vertical()
            .id_salt(label)
            .max_height(m::DIALOG_VALUE_MAX_H)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let response = ui.add(egui::Label::new(value).selectable(false).wrap());
                super::paint::copy_value(ui, response.rect, value);
            });
    });
}

/// Progress bar over the available width; `share` is 0–1.
pub fn progress(ui: &mut Ui, share: f32) {
    let size = Vec2::new(ui.available_width(), m::PROGRESS_BAR_H);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let (left, top) = (rect.left().round(), rect.top().round());
    let (right, bottom) = (left + size.x.floor() - 1., top + size.y - 1.);
    let painter = ui.painter();
    super::paint::fill(painter, left, top, right, bottom, pal::BUTTON_FILL);
    let filled = ((right - left - 1.) * share.clamp(0., 1.)).round();
    if filled > 0. {
        super::paint::fill(
            painter,
            left + 1.,
            top + 1.,
            left + filled,
            bottom - 1.,
            pal::PROGRESS,
        );
    }
    super::paint::outline(painter, left, top, right, bottom, pal::BUTTON_BORDER);
}

/// Win32 check box without a label; returns a response marked changed on toggle.
pub fn switch(ui: &mut Ui, on: &mut bool) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(Vec2::splat(CHECK_BOX_SIZE), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let painter = ui.painter();
    let border = if response.hovered() {
        pal::BUTTON_HOVER_BORDER
    } else {
        BOX_BORDER
    };
    let r = egui::Rect::from_min_size(rect.min.round(), rect.size());
    super::paint::fill(
        painter,
        r.left(),
        r.top(),
        r.right() - 1.,
        r.bottom() - 1.,
        pal::WHITE,
    );
    super::paint::outline(
        painter,
        r.left(),
        r.top(),
        r.right() - 1.,
        r.bottom() - 1.,
        border,
    );
    if *on {
        glyphs::paint_mask(painter, Glyph::Tick, r.min, pal::TEXT);
    }
    response
}

/// Side of a check box
pub(super) const CHECK_BOX_SIZE: f32 = 13.;

/// Mark of a check box `r`.
pub(super) fn tick_glyph(painter: &egui::Painter, r: egui::Rect, ink: egui::Color32) {
    painter.line(
        vec![
            pos2(r.left() + 3., r.center().y),
            pos2(r.left() + 5.5, r.bottom() - 3.5),
            pos2(r.right() - 3., r.top() + 3.5),
        ],
        Stroke::new(1.5, ink),
    );
}

/// Check box border (own design)
const BOX_BORDER: egui::Color32 = egui::Color32::from_rgb(0x33, 0x33, 0x33);

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect};

    /// One pass with the dialog (if `shown`); returns its rectangle.
    fn pass(ctx: &Context, shown: bool, events: Vec<Event>) -> Rect {
        let id = Id::new("test-dialog");
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 700.))),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            if shown {
                let content = |ui: &mut Ui| {
                    ui.label("content");
                };
                assert!(window(ui.ctx(), id, "Title", content, |_| {}));
            }
        });
        output.textures_delta.clear();
        egui::AreaState::load(ctx, id).unwrap().rect()
    }

    fn press(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    fn drag(ctx: &Context, from: Pos2, by: Vec2) -> Rect {
        pass(ctx, true, vec![Event::PointerMoved(from)]);
        pass(ctx, true, vec![press(from, true)]);
        pass(ctx, true, vec![Event::PointerMoved(from + by / 2.)]);
        pass(ctx, true, vec![Event::PointerMoved(from + by)]);
        pass(ctx, true, vec![press(from + by, false)]);
        pass(ctx, true, vec![])
    }

    #[test]
    fn dragged_by_the_title_bar_inside_the_main_window_and_centred_when_reopened() {
        let ctx = Context::default();
        for _ in 0..3 {
            pass(&ctx, true, vec![]);
        }
        let start = pass(&ctx, true, vec![]);
        assert!((start.center() - pos2(500., 350.)).length() < 2., "{start}");

        let title = start.min + Vec2::new(60., 12.);
        let moved = drag(&ctx, title, Vec2::new(120., -80.));
        assert_eq!(moved.min - start.min, Vec2::new(120., -80.));
        assert_eq!(moved.size(), start.size());

        let body = moved.min + Vec2::new(200., m::TITLE_BOTTOM + 20.);
        assert_eq!(drag(&ctx, body, Vec2::new(50., 50.)), moved);

        let title = moved.min + Vec2::new(60., 12.);
        let edge = drag(&ctx, title, Vec2::new(-2000., 2000.));
        assert!(edge.left() >= -1. && edge.bottom() <= 701., "{edge}");
        assert!(edge.left() <= 1. && edge.bottom() >= 699., "{edge}");

        for _ in 0..2 {
            pass(&ctx, false, vec![]);
        }
        for _ in 0..3 {
            pass(&ctx, true, vec![]);
        }
        assert_eq!(pass(&ctx, true, vec![]), start);
    }
}
