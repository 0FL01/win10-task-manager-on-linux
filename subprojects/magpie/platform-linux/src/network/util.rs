/* src/network/utils.rs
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

use std::path::Path;

use magpie_platform::network::ConnectionKind;

/// NetworkManager DeviceType is a D-Bus unsigned 32-bit NMDeviceType:
/// https://networkmanager.dev/docs/api/latest/nm-dbus-types.html
///
/// Only map types that have an unambiguous counterpart in the sidebar.
/// Unknown/generic, new and unsupported types keep the kernel/name fallback.
/// In particular, TUN/TAP or an IP tunnel alone does not establish a VPN,
/// and bond/VLAN interfaces can carry the host's ordinary network traffic.
pub fn connection_kind_from_nm_id(if_type: u32, fallback: ConnectionKind) -> ConnectionKind {
    let kind = match if_type {
        1 => ConnectionKind::Wired,        // ETHERNET
        2 => ConnectionKind::Wireless,     // WIFI (not WIFI_P2P)
        5 => ConnectionKind::Bluetooth,    // BT
        8 => ConnectionKind::Wwan,         // MODEM
        9 => ConnectionKind::InfiniBand,   // INFINIBAND
        13 | 26 => ConnectionKind::Bridge, // BRIDGE, OVS_BRIDGE
        20 => ConnectionKind::Virtual,     // VETH
        29 => ConnectionKind::Vpn,         // WIREGUARD
        _ => ConnectionKind::Other,
    };
    merge_connection_kind(fallback, kind)
}

/// Optional metadata may refine the kernel classification, but cannot erase
/// a useful fallback merely because its type is unknown. Docker and Multipass
/// are more specific labels for virtual links than NM's bridge/veth types;
/// preserving them also keeps the existing sidebar virtual-adapter policy.
pub(super) fn merge_connection_kind(
    kernel: ConnectionKind,
    metadata: ConnectionKind,
) -> ConnectionKind {
    match (kernel, metadata) {
        (_, ConnectionKind::Other)
        | (
            ConnectionKind::Docker | ConnectionKind::Multipass,
            ConnectionKind::Bridge | ConnectionKind::Virtual,
        ) => kernel,
        _ => metadata,
    }
}

pub fn connection_kind_from_name(if_name: &str) -> ConnectionKind {
    if if_name.starts_with("bn") {
        ConnectionKind::Bluetooth
    } else if if_name.starts_with("br") || if_name.starts_with("virbr") {
        ConnectionKind::Bridge
    } else if if_name.starts_with("docker") {
        ConnectionKind::Docker
    } else if if_name.starts_with("eth") || if_name.starts_with("en") {
        ConnectionKind::Wired
    } else if if_name.starts_with("ib") {
        ConnectionKind::InfiniBand
    } else if if_name.starts_with("mp") {
        ConnectionKind::Multipass
    } else if if_name.starts_with("veth") {
        ConnectionKind::Virtual
    } else if if_name.starts_with("vpn") || if_name.starts_with("wg") {
        ConnectionKind::Vpn
    } else if if_name.starts_with("wl") || if_name.starts_with("ww") {
        ConnectionKind::Wireless
    } else if if_name.starts_with("mlan") {
        let path = Path::new("/sys/class/net").join(if_name).join("wireless");
        if path.exists() {
            ConnectionKind::Wireless
        } else {
            ConnectionKind::Other
        }
    } else {
        ConnectionKind::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nm_types_refine_ambiguous_names_without_erasing_virtual_subtypes() {
        for (name, nm_id, expected) in [
            ("veth123", 20, ConnectionKind::Virtual),
            ("renamed-peer", 20, ConnectionKind::Virtual),
            ("docker0", 13, ConnectionKind::Docker),
            ("mpqemubr0", 13, ConnectionKind::Multipass),
            ("mpqemubr0", 14, ConnectionKind::Multipass),
            ("br0", 13, ConnectionKind::Bridge),
            ("renamed-bridge", 26, ConnectionKind::Bridge),
            ("vpn0", 16, ConnectionKind::Vpn),
            ("vpn0", 17, ConnectionKind::Vpn),
            ("wg0", 29, ConnectionKind::Vpn),
            ("renamed-wg", 29, ConnectionKind::Vpn),
            ("tun0", 16, ConnectionKind::Other),
            ("tap0", 16, ConnectionKind::Other),
            ("wan.42", 11, ConnectionKind::Other),
            ("wlan0", 2, ConnectionKind::Wireless),
            ("renamed-wifi", 2, ConnectionKind::Wireless),
            ("enp2s0", 1, ConnectionKind::Wired),
            ("renamed-ethernet", 1, ConnectionKind::Wired),
            ("wwan0", 8, ConnectionKind::Wwan),
            ("ib0", 9, ConnectionKind::InfiniBand),
            ("bnep0", 5, ConnectionKind::Bluetooth),
        ] {
            assert_eq!(
                connection_kind_from_nm_id(nm_id, connection_kind_from_name(name)),
                expected,
                "{name}: NMDeviceType={nm_id}"
            );
        }
    }

    #[test]
    fn uninformative_nm_types_preserve_kernel_classification() {
        for nm_id in [0, 3, 4, 10, 11, 12, 14, 15, 16, 17, 35, u32::MAX] {
            for fallback in [
                ConnectionKind::Other,
                ConnectionKind::Bridge,
                ConnectionKind::Docker,
                ConnectionKind::Multipass,
                ConnectionKind::Virtual,
                ConnectionKind::Vpn,
                ConnectionKind::Wired,
                ConnectionKind::Wireless,
            ] {
                assert_eq!(
                    connection_kind_from_nm_id(nm_id, fallback),
                    fallback,
                    "NMDeviceType={nm_id}"
                );
            }
        }
    }
}
