/* crates/mc-ui/src/win10/mod.rs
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

//! Win10 Task Manager look (clean room, docs/win10-spec/spec.md).

pub mod chrome;
pub mod details;
pub mod dialog;
pub mod fan_spin;
pub mod flatlist;
pub mod fonts;
mod glyphs;
pub(crate) mod language_picker;
pub mod listview;
pub mod menu;
pub mod metrics;
pub mod paint;
pub mod palette;
pub mod performance;
pub mod processes;
pub mod services;
pub mod style;

/// Match query fragments independently of their position in the candidate string.
fn fold_table_search(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|ch| if ch == 'ς' { 'σ' } else { ch })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::fold_table_search;

    #[test]
    fn search_case_is_independent_of_greek_sigma_position() {
        for spelling in ["Σ", "σ", "ς"] {
            assert!(fold_table_search("ΟΣ").contains(&fold_table_search(spelling)));
        }
        assert_eq!(fold_table_search("PiPeWire"), "pipewire");
        assert_eq!(fold_table_search("СЛУЖБА"), "служба");
    }
}
