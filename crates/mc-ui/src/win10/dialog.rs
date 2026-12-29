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

use super::{metrics as m, palette as pal};

/// Centred dialog with the title bar of the main window and a row of `buttons`, which are
/// added from right to left, all on white. Returns `false` once the user closes it.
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
    egui::Window::new(title)
        .id(id)
        .title_bar(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, [0., 0.])
        .fixed_size([width, 0.])
        .frame(
            Frame::window(&style)
                .fill(pal::resolve(ctx, pal::WHITE))
                .inner_margin(Margin::ZERO),
        )
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            let bar = Vec2::new(width, m::TITLE_BOTTOM + 1.);
            let (rect, _) = ui.allocate_exact_size(bar, Sense::hover());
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
    let (rect, mut response) = ui.allocate_exact_size(Vec2::splat(13.), Sense::click());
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
        painter.line(
            vec![
                pos2(r.left() + 3., r.center().y),
                pos2(r.left() + 5.5, r.bottom() - 3.5),
                pos2(r.right() - 3., r.top() + 3.5),
            ],
            Stroke::new(1.5, pal::resolve(ui.ctx(), pal::TEXT)),
        );
    }
    response
}

/// Check box border (own design)
const BOX_BORDER: egui::Color32 = egui::Color32::from_rgb(0x33, 0x33, 0x33);
