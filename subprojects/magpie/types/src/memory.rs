/* src/memory.rs
 *
 * Copyright 2025 Mission Center Developers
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

include!(concat!(env!("OUT_DIR"), "/magpie.memory.rs"));

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message;

    // Old schema witness: prost must ignore new fields and preserve old tags.
    #[derive(Clone, PartialEq, Message)]
    struct OldMemoryProbe {
        #[prost(uint64, required, tag = "1")]
        mem_total: u64,
        #[prost(uint64, required, tag = "60")]
        zram_mem_used: u64,
    }

    #[test]
    fn optional_host_counters_are_wire_compatible() {
        let old_wire = Memory {
            mem_total: 1 << 30,
            zram_mem_used: 123,
            ..Default::default()
        }
        .encode_to_vec();
        let old = Memory::decode(&*old_wire).unwrap();
        assert_eq!(
            (old.gpu_active, old.gpu_reclaim, old.zram_mem_used_verified),
            (None, None, None)
        );
        let new_wire = Memory {
            gpu_active: Some(0),
            gpu_reclaim: Some(4096),
            zram_mem_used_verified: Some(123),
            ..old
        }
        .encode_to_vec();
        let old_reader = OldMemoryProbe::decode(&*new_wire).unwrap();
        assert_eq!(old_reader.mem_total, 1 << 30);
        assert_eq!(old_reader.zram_mem_used, 123);
        let roundtrip = Memory::decode(&*new_wire).unwrap();
        assert_eq!(
            (
                roundtrip.gpu_active,
                roundtrip.gpu_reclaim,
                roundtrip.zram_mem_used_verified
            ),
            (Some(0), Some(4096), Some(123))
        );
    }
}
