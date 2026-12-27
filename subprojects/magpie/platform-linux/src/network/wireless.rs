/* src/network/wireless.rs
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

use tokio::runtime::Handle;
use zbus::zvariant::OwnedObjectPath;
use zbus::Proxy;

use crate::sync;
use magpie_platform::network::{Connection, ConnectionState, WirelessConnection};

use super::nl80211;

/// Runs on the metadata worker; driver requests must never hold up the IPC sampler.
pub(super) fn refresh_link(connection: &mut Connection) {
    if !matches!(
        connection.state(),
        ConnectionState::Connected | ConnectionState::Unknown
    ) {
        return;
    }
    let link = nl80211::link(&connection.id).unwrap_or_default();
    let wireless = connection.wireless_connection.get_or_insert_default();
    wireless.frequency_mhz = link.frequency_mhz.or(wireless.frequency_mhz);
    wireless.rx_bitrate_kbps = link.rx_kbps;
    wireless.tx_bitrate_kbps = link.tx_kbps;
    wireless.channel = wireless.frequency_mhz.and_then(channel);
}

// Primary channel frequency, not the center of the whole bonded channel.
fn channel(mhz: u32) -> Option<u32> {
    match mhz {
        2412..=2472 if (mhz - 2407).is_multiple_of(5) => Some((mhz - 2407) / 5),
        2484 => Some(14),
        4910..=4980 if mhz.is_multiple_of(5) => Some((mhz - 4000) / 5),
        5005..=5925 if mhz.is_multiple_of(5) => Some((mhz - 5000) / 5),
        5935 => Some(2),
        5955..=7115 if mhz.is_multiple_of(5) => Some((mhz - 5950) / 5),
        58320..=69120 if (mhz - 56160).is_multiple_of(2160) => Some((mhz - 56160) / 2160),
        _ => None,
    }
}

pub fn wireless_connection(
    if_name: &str,
    rt: &Handle,
    device_proxy: &Proxy,
) -> (Option<WirelessConnection>, Option<u64>) {
    let device_path = device_proxy.path();

    let device_proxy = match sync!(
        rt,
        Proxy::new(
            device_proxy.connection(),
            "org.freedesktop.NetworkManager",
            device_path,
            "org.freedesktop.NetworkManager.Device.Wireless"
        )
    ) {
        Ok(p) => p,
        Err(e) => {
            log::warn!("Failed to get wireless device proxy for {if_name}: {e}");
            return (None, None);
        }
    };

    let speed_bytes_ps = match sync!(rt, device_proxy.get_property::<u32>("Bitrate")) {
        Ok(kbps) => kbps_to_bytes_ps(kbps),
        Err(e) => {
            log::warn!("Failed to get wireless device bitrate for {if_name}: {e}");
            None
        }
    };

    let access_point_object_path = match sync!(
        rt,
        device_proxy.get_property::<OwnedObjectPath>("ActiveAccessPoint")
    ) {
        Ok(p) => p,
        Err(e) => {
            log::warn!("Failed to get access point object path for {if_name}: {e}");
            return (None, speed_bytes_ps);
        }
    };

    let access_point_proxy = match sync!(
        rt,
        Proxy::new(
            device_proxy.connection(),
            "org.freedesktop.NetworkManager",
            access_point_object_path,
            "org.freedesktop.NetworkManager.AccessPoint"
        )
    ) {
        Ok(p) => p,
        Err(e) => {
            log::warn!("Failed to get access point proxy for {if_name}: {e}");
            return (None, speed_bytes_ps);
        }
    };

    let ssid = match sync!(rt, access_point_proxy.get_property::<Vec<u8>>("Ssid")) {
        Ok(v) => Some(String::from_utf8_lossy(&v).to_string()),
        Err(e) => {
            log::warn!("Failed to get SSID for {if_name}: {e}");
            None
        }
    };

    let frequency_mhz = match sync!(rt, access_point_proxy.get_property::<u32>("Frequency")) {
        Ok(v) => Some(v),
        Err(e) => {
            log::warn!("Failed to get frequency for {if_name}: {e}");
            None
        }
    };

    let bitrate_kbps = match sync!(rt, access_point_proxy.get_property::<u32>("MaxBitrate")) {
        Ok(v) => Some(v),
        Err(e) => {
            log::warn!("Failed to get bitrate for {if_name}: {e}");
            None
        }
    };

    let signal_strength_percent = match sync!(rt, access_point_proxy.get_property::<u8>("Strength"))
    {
        Ok(p) => Some(p as u32),
        Err(e) => {
            log::warn!("Failed to get signal strength for {if_name}: {e}");
            None
        }
    };

    (
        Some(WirelessConnection {
            ssid,
            frequency_mhz,
            bitrate_kbps,
            signal_strength_percent,
            ..Default::default()
        }),
        speed_bytes_ps,
    )
}

fn kbps_to_bytes_ps(kbps: u32) -> Option<u64> {
    (kbps != 0).then_some(u64::from(kbps) * 125)
}

#[cfg(test)]
mod tests {
    use super::{channel, kbps_to_bytes_ps};

    #[test]
    fn primary_channel_from_frequency() {
        for (mhz, expected) in [
            (2412, 1),
            (2472, 13),
            (2484, 14),
            (4920, 184),
            (5180, 36),
            (5935, 2),
            (5955, 1),
            (7115, 233),
            (58320, 1),
            (69120, 6),
        ] {
            assert_eq!(channel(mhz), Some(expected));
        }
        for mhz in [0, 2413, 5000, 5181, 5950, 7125] {
            assert_eq!(channel(mhz), None);
        }
    }

    #[test]
    fn wireless_bitrate_conversion() {
        assert_eq!(kbps_to_bytes_ps(54_000), Some(6_750_000));
        assert_eq!(kbps_to_bytes_ps(0), None);
        assert_eq!(kbps_to_bytes_ps(u32::MAX), Some(536_870_911_875));
    }
}
