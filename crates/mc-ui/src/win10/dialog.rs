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
    Align, Align2, Area, Context, Frame, Id, Key, LayerId, Layout, Margin, Modifiers, Order,
    Response, RichText, ScrollArea, Sense, Stroke, Ui, Vec2, pos2,
};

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
    let options = ModalOptions::default();
    show(ctx, id, title, Order::Middle, options, content, buttons)
}

/// What can differ from the usual modal dialog.
pub struct ModalOptions {
    pub width: f32,
    /// Without it there is no close button and Escape does nothing
    pub closable: bool,
}

impl Default for ModalOptions {
    fn default() -> Self {
        Self {
            width: m::DIALOG_W,
            closable: true,
        }
    }
}

/// [`window`] that takes the pointer and the keyboard from everything below it until it is
/// closed, also with Escape.
pub fn modal(
    ctx: &Context,
    id: Id,
    title: &str,
    content: impl FnOnce(&mut Ui),
    buttons: impl FnOnce(&mut Ui),
) -> bool {
    modal_with(ctx, id, title, ModalOptions::default(), content, buttons)
}

/// [`modal`] with other than the usual options.
pub fn modal_with(
    ctx: &Context,
    id: Id,
    title: &str,
    options: ModalOptions,
    content: impl FnOnce(&mut Ui),
    buttons: impl FnOnce(&mut Ui),
) -> bool {
    let closable = options.closable;
    let order = Order::Foreground;
    let layer = LayerId::new(order, id);
    let topmost = ctx.memory_mut(|memory| {
        memory.set_modal_layer(layer);
        let top = memory.top_modal_layer() == Some(layer);
        if !top && let Some(focus) = memory.focused() {
            memory.surrender_focus(focus);
        }
        top
    });
    // Nothing is painted: as in Windows, the main window does not change
    Area::new(id.with("below"))
        .order(Order::Middle)
        .fixed_pos(ctx.content_rect().min)
        .show(ctx, |ui| {
            ui.allocate_exact_size(ctx.content_rect().size(), Sense::click_and_drag());
        });
    let open = show(ctx, id, title, order, options, content, buttons);
    let escape = closable && topmost && consume_initial_key(ctx, Key::Escape);
    open && !escape
}

/// Only the window containing keyboard focus owns nonmodal shortcuts. Looking
/// up the response uses the previous pass when the current UI is not drawn yet.
pub(crate) fn window_has_focus(ctx: &Context, id: Id) -> bool {
    let focused = ctx.memory(|memory| memory.focused());
    focused
        .and_then(|widget| ctx.read_response(widget))
        .is_some_and(|response| response.layer_id == LayerId::new(Order::Middle, id))
}

/// Dismiss only for a new key press, not a held Enter/Escape repeating on the
/// next dialog exposed after the original one closed.
pub(crate) fn consume_initial_key(ctx: &Context, key: Key) -> bool {
    ctx.input_mut(|input| {
        let initial = input.events.iter().any(|event| {
            matches!(event,
                egui::Event::Key { key: event_key, modifiers, pressed: true, repeat: false, .. }
                if *event_key == key && *modifiers == Modifiers::NONE
            )
        });
        initial && input.consume_key(Modifiers::NONE, key)
    })
}

/// Whether Enter was pressed for the default button, not for a focused widget.
pub fn default_pressed(ctx: &Context, id: Id) -> bool {
    ctx.memory(|memory| {
        memory.top_modal_layer() == Some(LayerId::new(Order::Foreground, id))
            && memory.focused().is_none()
    }) && consume_initial_key(ctx, Key::Enter)
}

/// Height the content of a dialog can take in the main window.
pub fn content_room(ctx: &Context) -> f32 {
    let frame = m::TITLE_BOTTOM + 1. + 2. * f32::from(m::DIALOG_PAD_Y) + m::DIALOG_BUTTONS_H;
    (ctx.content_rect().height() - 2. * m::DIALOG_GUTTER - frame).max(0.)
}

/// Content that scrolls when the main window is too low for it.
pub fn scroll(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    let room = content_room(ui.ctx());
    // The dialog grows with its content, so the height available here says nothing
    ScrollArea::vertical()
        .max_height(room)
        .min_scrolled_height(room)
        .auto_shrink([false, true])
        .show(ui, content);
}

fn show(
    ctx: &Context,
    id: Id,
    title: &str,
    order: Order,
    options: ModalOptions,
    content: impl FnOnce(&mut Ui),
    buttons: impl FnOnce(&mut Ui),
) -> bool {
    let width = options
        .width
        .min(ctx.content_rect().width() - 2. * m::DIALOG_GUTTER);
    let style = ctx.global_style();
    let mut open = true;
    let shift_id = id.with("shift");
    let pass = ctx.cumulative_pass_nr();
    let mut shift = ctx
        .data(|data| data.get_temp::<Shift>(shift_id))
        .filter(|shift| shift.pass + 1 >= pass)
        .unwrap_or_default();
    shift.pass = pass;
    let frame = Frame::window(&style)
        .fill(pal::resolve(ctx, pal::WHITE))
        .inner_margin(Margin::ZERO);
    // Not `egui::Window`: when the content grows, that cuts it to the old size for one frame
    let shown = Area::new(id)
        .order(order)
        .anchor(Align2::CENTER_CENTER, shift.now)
        .show(ctx, |ui| {
            frame.show(ui, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 0.;
                let bar = Vec2::new(width, m::TITLE_BOTTOM + 1.);
                let (rect, title_bar) = ui.allocate_exact_size(bar, Sense::drag());
                if title_bar.drag_started() {
                    shift.at_drag_start = shift.now;
                }
                if let Some(delta) = title_bar.total_drag_delta() {
                    shift.now = shift.at_drag_start + delta;
                }
                open = !super::chrome::dialog_title_bar(ui, rect, title, options.closable);
                Frame::new()
                    .inner_margin(Margin::symmetric(m::DIALOG_PAD_X, m::DIALOG_PAD_Y))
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
                        light_buttons(ui);
                        buttons(ui);
                    },
                );
            });
        });
    let room = (ctx.content_rect().size() - shown.response.rect.size()) / 2.;
    let room = room.max(Vec2::ZERO);
    shift.now = shift.now.clamp(-room, room).round();
    ctx.data_mut(|data| data.insert_temp(shift_id, shift));
    open
}

/// Gives the buttons of `ui` the look of the bottom row: white with a light border.
pub fn light_buttons(ui: &mut Ui) {
    let fill = pal::resolve(ui.ctx(), pal::WHITE);
    let border = pal::resolve(ui.ctx(), pal::DIALOG_BUTTON_BORDER);
    let normal = &mut ui.visuals_mut().widgets.inactive;
    normal.weak_bg_fill = fill;
    normal.bg_stroke.color = border;
}

/// Button of a dialog; the default one, pressed by Enter, has a blue border.
pub fn button(ui: &mut Ui, label: &str, enabled: bool, default: bool) -> Response {
    let mut button = egui::Button::new(label).min_size(m::DIALOG_BUTTON);
    if enabled && default {
        let blue = pal::resolve(ui.ctx(), pal::BUTTON_HOVER_BORDER);
        button = button.stroke(Stroke::new(1., blue));
    }
    ui.add_enabled(enabled, button)
}

/// Draws a single-line text field over the available width, with a blue border while it has focus.
pub fn text_field(ui: &mut Ui, field: egui::TextEdit<'_>) -> Response {
    let response = super::paint::text_edit(
        ui,
        field
            .desired_width(f32::INFINITY)
            .min_size(Vec2::new(0., m::TEXT_FIELD_H))
            .vertical_align(Align::Center),
    );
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

/// Row of a grey label and what `value` draws to its right.
pub fn row(ui: &mut Ui, label_width: f32, label: &str, value: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().interact_size.y = 0.;
        ui.spacing_mut().item_spacing.x = 0.;
        let size = Vec2::new(label_width, 0.);
        ui.allocate_ui_with_layout(size, Layout::top_down(Align::Min), |ui| {
            ui.set_width(label_width);
            caption(ui, label);
        });
        ui.add_space(m::DIALOG_LABEL_GAP);
        value(ui);
    });
}

/// [`row`] with a value that a click copies; `tooltip` explains the value. A long value wraps,
/// a very long one scrolls.
pub fn property(ui: &mut Ui, label_width: f32, label: &str, value: &str, tooltip: Option<&str>) {
    row(ui, label_width, label, |ui| {
        egui::ScrollArea::vertical()
            // Not the label: groups of one dialog can have the same one
            .id_salt(ui.next_auto_id())
            .max_height(m::DIALOG_VALUE_MAX_H)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let response = ui.add(egui::Label::new(value).selectable(false).wrap());
                super::paint::copy_value_with_tooltip(ui, response.rect, value, tooltip);
            });
    });
}

/// Width of the widest of `labels` for [`row`], at most half of the dialog.
pub fn labels_width<'a>(ui: &Ui, labels: impl IntoIterator<Item = &'a str>) -> f32 {
    labels
        .into_iter()
        .map(|label| label_width(ui, label))
        .fold(0., f32::max)
        .min((ui.available_width() / 2.).floor())
}

/// Rows of [`property`] with the values in one column.
pub fn properties(ui: &mut Ui, rows: &[(String, String)]) {
    let label_width = labels_width(ui, rows.iter().map(|(label, _)| label.as_str()));
    for (label, value) in rows {
        property(ui, label_width, label, value, None);
    }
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
    fn modal_keeps_clicks_from_what_is_below_and_closes_with_escape() {
        for modal_shown in [false, true] {
            let ctx = Context::default();
            let mut clicks = 0;
            let mut open = true;
            let at = pos2(40., 40.);
            let escape = Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            };
            let moved = || vec![Event::PointerMoved(at)];
            for events in [
                vec![],
                vec![],
                moved(),
                vec![press(at, true)],
                vec![press(at, false)],
                vec![escape],
            ] {
                assert!(open);
                let input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 700.))),
                    events,
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    let below = Rect::from_min_size(Pos2::ZERO, Vec2::splat(80.));
                    if ui.put(below, egui::Button::new("below")).clicked() {
                        clicks += 1;
                    }
                    if modal_shown {
                        open = modal(ui.ctx(), Id::new("modal"), "Title", |_| {}, |_| {});
                    }
                });
                output.textures_delta.clear();
            }
            assert_eq!(clicks, usize::from(!modal_shown));
            assert_eq!(open, !modal_shown);
        }
    }

    #[test]
    fn modal_without_a_close_button_ignores_escape_and_takes_its_width() {
        let ctx = Context::default();
        let id = Id::new("wide");
        for _ in 0..4 {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 700.))),
                events: vec![Event::Key {
                    key: Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let options = ModalOptions {
                    width: 500.,
                    closable: false,
                };
                assert!(modal_with(ui.ctx(), id, "Title", options, |_| {}, |_| {}));
            });
            output.textures_delta.clear();
        }
        let width = egui::AreaState::load(&ctx, id).unwrap().rect().width();
        assert!((width - 500.).abs() <= 2., "{width}");
    }

    #[test]
    fn groups_with_the_same_label_do_not_share_ids() {
        let ctx = Context::default();
        let rows = [("Form factor".to_owned(), "DIMM".to_owned())];
        for _ in 0..3 {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 700.))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                ui.ctx()
                    .options_mut(|options| options.warn_on_id_clash = true);
                let content = |ui: &mut Ui| {
                    properties(ui, &rows);
                    separator(ui);
                    properties(ui, &rows);
                };
                modal(ui.ctx(), Id::new("groups"), "Title", content, |_| {});
            });
            output.textures_delta.clear();
            for shape in &output.shapes {
                if let egui::Shape::Text(text) = &shape.shape {
                    let text = &text.galley.job.text;
                    assert!(!text.contains("use of"), "{text}");
                }
            }
        }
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
