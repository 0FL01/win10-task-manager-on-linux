/* Copyright 2026 Mission Center Developers
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
//! Compact vertical module diagrams alongside Performance metadata.
use crate::{
    cx::{Command, Cx},
    win10::{
        dialog, metrics as m,
        paint::{self, Font},
        palette as pal,
    },
};
use egui::{Align, Rect, Ui, vec2};
use mc_core::{
    format::{DataType, to_human_readable_nice},
    i18n::{i18n, n_, pi18n},
    spd::{SpdModule, decode, match_slot},
};
use mc_magpie::{MemoryDevice, Readings, SpdEeprom};

pub(super) fn slot_is_empty(slot: &MemoryDevice) -> bool {
    slot.present == Some(false)
}

/// Old fixtures have no presence flag: their positive capacities remain usable,
/// but their zero capacities cannot distinguish empty slots from unknown sizes.
pub(super) fn known_capacity(slot: &MemoryDevice) -> Option<u64> {
    if slot_is_empty(slot) {
        Some(0)
    } else {
        (slot.size > 0).then_some(slot.size)
    }
}

/// A missing record is not an empty slot. Indexed inventories must cover every
/// expected slot exactly once; old fixtures may omit all indices, but not some.
pub(super) fn inventory_complete(slots: &[MemoryDevice], max_devices: u64) -> bool {
    if max_devices == 0 || slots.len() as u64 != max_devices {
        return false;
    }
    let mut indices = std::collections::BTreeSet::new();
    for slot in slots {
        if let Some(index) = slot.slot_index
            && (u64::from(index) >= max_devices || !indices.insert(index))
        {
            return false;
        }
    }
    indices.is_empty() || indices.len() == slots.len()
}

pub(super) fn capacity_label(slot: &MemoryDevice) -> String {
    match known_capacity(slot) {
        Some(0) => pi18n("memory slot", "Empty"),
        Some(size) if size.is_multiple_of(1024 * 1024 * 1024) => {
            format!("{} GiB", size / (1024 * 1024 * 1024))
        }
        Some(size) => to_human_readable_nice(size as f32, &DataType::MemoryBytes),
        None => i18n("Unknown"),
    }
}

fn speed_label(slot: &MemoryDevice) -> &'static str {
    if slot.speed_configured == Some(true) {
        n_("Configured speed (SMBIOS)")
    } else {
        n_("Speed (SMBIOS)")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SlotIcon {
    Empty,
    Dimm,
    SoDimm,
    Chip,
}

fn slot_icon(slot: &MemoryDevice) -> SlotIcon {
    if slot_is_empty(slot) || (slot.size == 0 && slot.present != Some(true)) {
        return SlotIcon::Empty;
    }
    let mut form = slot.form_factor.to_ascii_uppercase();
    form.retain(|c| !matches!(c, ' ' | '-' | '_'));
    // Explicit module packaging takes precedence over the LPDDR heuristic:
    // LPDDR5X is also available on replaceable LPCAMM2 modules.
    if form.contains("SODIMM") {
        SlotIcon::SoDimm
    } else if form.contains("DIMM") || form.contains("CAMM") {
        SlotIcon::Dimm
    } else if matches!(form.as_str(), "ROWOFCHIPS" | "DIE")
        || slot
            .ram_type
            .trim()
            .to_ascii_uppercase()
            .starts_with("LPDDR")
    {
        SlotIcon::Chip
    } else {
        SlotIcon::Dimm
    }
}

/// Own schematic: a square package with four banks of leads and a pin-one mark.
fn paint_chip(p: &egui::Painter, area: Rect) {
    let side = area
        .width()
        .min(area.height())
        .min(m::MEMORY_CHIP_SIZE)
        .floor();
    let x = (area.center().x - side / 2.).round();
    let y = (area.center().y - side / 2.).round();
    let package =
        Rect::from_min_size(egui::pos2(x, y), vec2(side, side)).shrink(m::MEMORY_CHIP_LEAD);
    let line = pal::MEMORY.line;
    let (left, top) = (package.left(), package.top());
    let (right, bottom) = (package.right() - 1., package.bottom() - 1.);
    paint::fill(p, left, top, right, bottom, pal::MEMORY.fill);
    paint::outline(p, left, top, right, bottom, line);
    let inset = m::MEMORY_CHIP_INSET;
    paint::outline(
        p,
        left + inset,
        top + inset,
        right - inset,
        bottom - inset,
        line,
    );
    let mark = m::MEMORY_CHIP_MARK;
    paint::fill(
        p,
        left + mark,
        top + mark,
        left + mark + 1.,
        top + mark + 1.,
        line,
    );
    for i in 1..=m::MEMORY_CHIP_PINS {
        let offset = (package.width() * i as f32 / (m::MEMORY_CHIP_PINS + 1) as f32).round() - 1.;
        let px = left + offset;
        let py = top + offset;
        paint::fill(p, px, y, px + 1., top - 1., line);
        paint::fill(p, px, bottom + 1., px + 1., y + side - 1., line);
        paint::fill(p, x, py, left - 1., py + 1., line);
        paint::fill(p, right + 1., py, x + side - 1., py + 1., line);
    }
}

fn paint_slot(p: &egui::Painter, area: Rect, icon: SlotIcon) {
    if icon == SlotIcon::Chip {
        paint_chip(p, area);
        return;
    }
    let occupied = icon != SlotIcon::Empty;
    let height = area.height();
    let drawing = Rect::from_center_size(area.center(), vec2(m::MEMORY_SLOT_DRAW_W, height));
    paint::outline(
        p,
        drawing.left(),
        drawing.top(),
        drawing.right(),
        drawing.bottom(),
        if occupied {
            pal::MEMORY.line
        } else {
            pal::LABEL
        },
    );
    if occupied {
        paint::fill(
            p,
            drawing.left() + 1.,
            drawing.top() + 1.,
            drawing.right() - 1.,
            drawing.bottom() - 1.,
            pal::MEMORY.fill,
        );
        let chips = if icon == SlotIcon::SoDimm { 4 } else { 8 };
        let pitch = (height - 8.) / chips as f32;
        for chip in 0..chips {
            let y = drawing.top() + 4. + chip as f32 * pitch;
            paint::outline(
                p,
                drawing.left() + 4.,
                y,
                drawing.right() - 4.,
                y + pitch - 3.,
                pal::MEMORY.line,
            );
        }
        paint::vline(
            p,
            drawing.right() - 2.,
            drawing.top() + 4.,
            drawing.bottom() - 4.,
            pal::MEMORY.line,
        );
        paint::hline(
            p,
            drawing.right() - 3.,
            drawing.right(),
            drawing.top() + height * 0.42,
            pal::WHITE,
        );
    } else {
        paint::fill(
            p,
            drawing.left() + 1.,
            drawing.top() + 1.,
            drawing.right() - 1.,
            drawing.bottom() - 1.,
            pal::MEMORY_EMPTY_FILL,
        );
    }
}

pub struct MemorySlots {
    slots: Vec<MemoryDevice>,
    total: u64,
    modules: Vec<SpdModule>,
    rejected: Vec<(String, String)>,
    status: mc_core::i18n::StatusText,
    pending: bool,
    selected: Option<usize>,
    privileged: bool,
}

impl MemorySlots {
    pub fn new(readings: &Readings) -> Self {
        Self {
            slots: readings.mem_devices.clone(),
            total: readings.mem_info.max_devices,
            modules: vec![],
            rejected: vec![],
            status: mc_core::i18n::StatusText::default(),
            pending: false,
            selected: None,
            privileged: false,
        }
    }
    /// Returns whether the static inventory labels need refreshing.
    pub fn update(&mut self, readings: &Readings) -> bool {
        let changed = self.slots != readings.mem_devices;
        if changed {
            self.slots.clone_from(&readings.mem_devices);
            self.selected = None;
        }
        let total_changed = self.total != readings.mem_info.max_devices;
        self.total = readings.mem_info.max_devices;
        changed || total_changed
    }
    pub fn clear_privileged_spd(&mut self) {
        if self.privileged {
            self.modules.clear();
            self.rejected.clear();
            self.status.clear();
        }
        self.privileged = false;
    }
    pub fn set_pending(&mut self, pending: bool) {
        self.pending = pending;
    }
    pub fn update_spd(&mut self, privileged: bool, result: &Result<Vec<SpdEeprom>, String>) {
        self.privileged = privileged;
        self.pending = false;
        self.modules.clear();
        self.rejected.clear();
        match result {
            Ok(eeproms) => {
                for eeprom in eeproms {
                    match decode(eeprom) {
                        Ok(module) => self.modules.push(module),
                        Err(error) => self.rejected.push((eeprom.source.clone(), error)),
                    }
                }
                self.status = if eeproms.is_empty() {
                    mc_core::i18n::StatusText::Message(mc_core::i18n::n_(
                        "No readable SPD EEPROMs. Enable extended hardware monitoring or check the kernel SPD driver.",
                    ))
                } else {
                    mc_core::i18n::StatusText::Message(mc_core::i18n::n_("SPD read completed."))
                };
            }
            Err(error) => self.status = mc_core::i18n::StatusText::Raw(error.clone()),
        }
    }
    pub fn ui(&mut self, ui: &mut Ui, rect: Rect, module_height: f32, cx: &mut Cx) {
        if self.privileged && !cx.config.extended_hardware_monitoring {
            self.clear_privileged_spd();
        }
        let painter = ui.painter().clone();
        paint::text(
            &painter,
            rect.left(),
            rect.top(),
            &i18n("Memory slots"),
            Font::Body,
            pal::LABEL,
            Align::Min,
        );
        let area = Rect::from_min_max(rect.min + vec2(0., m::MEMORY_SLOT_HEADER_H), rect.max);
        let cell_height = module_height + m::MEMORY_SLOT_LABEL_H;
        let cell_width = m::MEMORY_SLOT_W
            .min(((area.width() - m::MEMORY_SLOT_GAP) / 2.).max(m::MEMORY_SLOT_DRAW_W + 4.));
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("compact-memory-slots")
                .max_rect(area),
        );
        // Large server inventories stay reachable inside this compact metadata area.
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show(&mut child, |ui| {
                let columns = ((area.width() + m::MEMORY_SLOT_GAP)
                    / (cell_width + m::MEMORY_SLOT_GAP))
                    .floor()
                    .max(1.) as usize;
                let rows = self.slots.len().div_ceil(columns).max(1);
                let (grid, _) = ui.allocate_exact_size(
                    vec2(area.width(), rows as f32 * cell_height),
                    egui::Sense::hover(),
                );
                for (index, slot) in self.slots.iter().enumerate() {
                    let cell = Rect::from_min_size(
                        grid.min
                            + vec2(
                                (index % columns) as f32 * (cell_width + m::MEMORY_SLOT_GAP),
                                (index / columns) as f32 * cell_height,
                            ),
                        vec2(cell_width, cell_height),
                    );
                    if !ui.is_rect_visible(cell) {
                        continue;
                    }
                    let name = if slot.locator.is_empty() {
                        format!(
                            "{} {}",
                            i18n("Slot"),
                            slot.slot_index.map_or(index, |i| i as usize) + 1
                        )
                    } else {
                        slot.locator.clone()
                    };
                    let height = module_height;
                    let area = Rect::from_min_size(cell.min, vec2(cell_width, height));
                    let p = ui.painter();
                    paint_slot(p, area, slot_icon(slot));
                    let compact = name
                        .rsplit_once("DIMM")
                        .map(|(_, suffix)| suffix)
                        .filter(|suffix| !suffix.is_empty())
                        .unwrap_or(&name);
                    let short = paint::elide(p, compact, Font::Body, cell_width);
                    paint::text(
                        p,
                        cell.center().x,
                        cell.top() + height + m::MEMORY_SLOT_NAME_DY,
                        &short,
                        Font::Body,
                        pal::TEXT,
                        Align::Center,
                    );
                    let value = capacity_label(slot);
                    paint::text(
                        p,
                        cell.center().x,
                        cell.top() + height + m::MEMORY_SLOT_CAPACITY_DY,
                        &paint::elide(p, &value, Font::Body, cell_width),
                        Font::Body,
                        pal::LABEL,
                        Align::Center,
                    );
                    let tooltip = format!(
                        "{name}\n{value} · {}\n{}",
                        slot.form_factor,
                        i18n("Click to view module and read SPD")
                    );
                    let response = ui
                        .interact(
                            cell.intersect(ui.clip_rect()),
                            ui.id().with(("memory-slot", index)),
                            egui::Sense::click(),
                        )
                        .on_hover_text(tooltip);
                    if response.clicked() {
                        self.selected = Some(index);
                        if !slot_is_empty(slot) && !self.pending {
                            cx.send(Command::ReadSpd);
                            self.status.clear();
                        }
                    }
                }
                if self.slots.is_empty() {
                    ui.label(i18n("Firmware did not expose slot locations."));
                }
                if self.total > self.slots.len() as u64 {
                    ui.label(i18n("Additional slots have unknown locations."));
                }
            });
    }
    pub(super) fn modal_open(&self) -> bool {
        self.selected.is_some()
    }
    pub(super) fn module_dialog(&mut self, ctx: &egui::Context) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(slot) = self.slots.get(index) else {
            self.selected = None;
            return;
        };
        let title = if slot.locator.is_empty() {
            i18n("Memory module")
        } else {
            slot.locator.clone()
        };
        let content = |ui: &mut Ui| {
            if slot_is_empty(slot) {
                ui.label(pi18n("memory slot", "Empty"));
                return;
            }
            dialog::properties(ui, &slot_rows(slot));
            dialog::separator(ui);
            dialog::caption(
                ui,
                i18n(
                    "JEDEC capabilities stored on the module; these are not the currently applied timings.",
                ),
            );
            if self.pending {
                ui.label(i18n("Reading SPD…"));
                return;
            }
            ui.label(self.status.text());
            if let Some(module) = match_slot(slot, &self.modules, &self.slots) {
                dialog::properties(ui, &spd_rows(module));
            } else {
                if !self.modules.is_empty() {
                    ui.label(i18n("No unique SPD serial match. Choose an EEPROM below; bus addresses do not identify physical slots."));
                }
                for module in &self.modules {
                    let part = module.part_number.as_deref().unwrap_or("");
                    let title = format!("{} · {} · {part}", module.source, module.kind);
                    egui::CollapsingHeader::new(title)
                        .show(ui, |ui| dialog::properties(ui, &spd_rows(module)));
                }
            }
            for (source, error) in &self.rejected {
                ui.label(format!("{source}: {error}"));
            }
        };
        let mut close = false;
        let open = dialog::modal(
            ctx,
            egui::Id::new("memory-module"),
            &title,
            |ui| dialog::scroll(ui, content),
            |ui| close = dialog::button(ui, &i18n("Close"), true, true).clicked(),
        );
        if !open || close || dialog::default_pressed(ctx, egui::Id::new("memory-module")) {
            self.selected = None;
        }
    }
}

/// What the firmware reports about the module in `slot`.
fn slot_rows(slot: &MemoryDevice) -> Vec<(String, String)> {
    let mut rows = vec![(i18n(n_("Capacity")), capacity_label(slot))];
    for (label, value) in [
        (n_("Form factor"), Some(&slot.form_factor)),
        (n_("Type"), Some(&slot.ram_type)),
        (n_("Manufacturer"), slot.manufacturer.as_ref()),
        (n_("Part number"), slot.part_number.as_ref()),
        (n_("Serial number"), slot.serial_number.as_ref()),
    ] {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            rows.push((i18n(label), value.clone()));
        }
    }
    if slot.speed > 0 {
        rows.push((i18n(speed_label(slot)), format!("{} MT/s", slot.speed)));
    } else if let Some(rate) = slot.peak_rate_mts {
        rows.push((i18n(n_("Peak transfer rate:")), format!("{rate} MT/s")));
    }
    if let Some(voltage) = slot.configured_voltage_v {
        let label = i18n(n_("Configured voltage (SMBIOS)"));
        rows.push((label, format!("{voltage:.3} V")));
    }
    if slot.rank > 0 {
        rows.push((i18n(n_("Ranks (SMBIOS)")), slot.rank.to_string()));
    }
    rows
}

/// What the EEPROM of the module says.
fn spd_rows(module: &SpdModule) -> Vec<(String, String)> {
    let mut rows = vec![
        (i18n(n_("SPD source")), module.source.clone()),
        (i18n(n_("Form factor")), module.form_factor.clone()),
    ];
    if let Some(part) = &module.part_number {
        rows.push((i18n(n_("Part number")), part.clone()));
    }
    if let Some(serial) = &module.serial {
        rows.push((i18n(n_("Serial number")), serial.clone()));
    }
    let timings = module.rows.iter();
    rows.extend(timings.map(|(label, value)| (i18n(label), value.to_string())));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn complete_inventory_requires_exact_count_and_consistent_indices() {
        let mut slots = vec![MemoryDevice::default(); 2];
        assert!(
            inventory_complete(&slots, 2),
            "legacy inventory without indices"
        );
        assert!(!inventory_complete(&slots, 0));
        assert!(!inventory_complete(&slots, 1));
        assert!(!inventory_complete(&slots, 3));
        assert!(!inventory_complete(&[], 0));
        slots[0].slot_index = Some(0);
        assert!(
            !inventory_complete(&slots, 2),
            "mixed legacy/indexed records"
        );
        slots[1].slot_index = Some(1);
        assert!(inventory_complete(&slots, 2));
        slots.swap(0, 1);
        assert!(inventory_complete(&slots, 2), "order is not significant");
        slots[0].slot_index = Some(0);
        assert!(!inventory_complete(&slots, 2), "duplicate slot");
        slots[0].slot_index = Some(2);
        assert!(
            !inventory_complete(&slots, 2),
            "missing slot and extra index"
        );
    }

    #[test]
    fn soldered_memory_is_not_a_replaceable_lpddr_module() {
        let mut slot = MemoryDevice {
            size: 16 << 30,
            form_factor: "Row Of Chips".into(),
            ..Default::default()
        };
        assert!(slot_icon(&slot) == SlotIcon::Chip);
        slot.form_factor.clear();
        slot.ram_type = "LPDDR5X".into();
        assert!(slot_icon(&slot) == SlotIcon::Chip);
        slot.form_factor = "LPCAMM2".into();
        assert!(slot_icon(&slot) == SlotIcon::Dimm);
        slot.present = Some(false);
        assert!(slot_icon(&slot) == SlotIcon::Empty);
    }

    #[test]
    fn old_fixture_defaults_preserve_capacity_without_claiming_empty_or_configured() {
        let slot: MemoryDevice = serde_json::from_str(
            r#"{"size":8589934592,"form_factor":"DIMM","locator":"A1","bank_locator":"","ram_type":"DDR4","speed":3200,"rank":1}"#,
        )
        .unwrap();
        assert_eq!(slot.present, None);
        assert_eq!(slot.speed_configured, None);
        assert_eq!(known_capacity(&slot), Some(8589934592));
        assert_eq!(speed_label(&slot), "Speed (SMBIOS)");
        let unknown = MemoryDevice { size: 0, ..slot };
        assert!(!slot_is_empty(&unknown));
        assert_eq!(capacity_label(&unknown), "Unknown");
        let empty = MemoryDevice {
            present: Some(false),
            ..unknown
        };
        assert!(slot_is_empty(&empty));
        assert_eq!(capacity_label(&empty), "Empty");
    }

    #[test]
    fn revocation_clears_privileged_spd_even_when_page_is_hidden() {
        let mut slots = MemorySlots::new(&Readings::new());
        let corrupt = SpdEeprom {
            source: "0-0050".into(),
            driver: "ee1004".into(),
            hex: "00".into(),
        };
        slots.update_spd(true, &Ok(vec![corrupt.clone()]));
        assert_eq!(slots.rejected.len(), 1);
        slots.clear_privileged_spd();
        assert!(slots.rejected.is_empty());
        slots.update_spd(false, &Ok(vec![corrupt]));
        slots.clear_privileged_spd();
        assert_eq!(slots.rejected.len(), 1);
    }
}
