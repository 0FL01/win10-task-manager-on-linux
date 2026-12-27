/* src/network/mod.rs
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

use std::collections::HashMap;

use magpie_platform::network::{Connection, ConnectionKind};

use crate::async_runtime;
use crate::network::network_wrapper::NetworkWrapper;
use crate::{sync, system_bus};

use interface_iter::InterfaceIter;
use network_manager::NetworkManagerProxy;

mod device_name;
mod interface_iter;
mod ip;
mod kernel;
mod network_manager;
mod network_wrapper;
mod nl80211;
mod stats;
mod util;
mod wireless;

struct TransferStats {
    pub tx_bytes: u64,
    pub rx_bytes: u64,

    pub update_timestamp: std::time::Instant,
}

#[derive(Default)]
pub struct NetworkCache {
    proxy: Option<NetworkManagerProxy<'static>>,

    connection_wrappers: HashMap<String, NetworkWrapper>,
    connections: HashMap<String, Connection>,

    device_name_cache: HashMap<String, String>,
}

impl magpie_platform::network::NetworkCache for NetworkCache {
    type Sampler = kernel::Sampler;

    fn new() -> Self
    where
        Self: Sized,
    {
        Self::default()
    }

    fn refresh(&mut self) {
        let bus = system_bus();
        let rt = async_runtime();
        // NetworkManager is optional (e.g. systemd-networkd on NixOS). Do not
        // activate it merely to read kernel interface counters.
        let nm_available = bus.is_some_and(|bus| {
            sync!(rt, zbus::fdo::DBusProxy::new(bus))
                .ok()
                .and_then(|dbus| {
                    let name =
                        zbus::names::BusName::try_from("org.freedesktop.NetworkManager").ok()?;
                    sync!(rt, dbus.name_has_owner(name)).ok()
                })
                .unwrap_or(false)
        });
        if nm_available && self.proxy.is_none() {
            self.proxy = bus.and_then(|bus| sync!(rt, NetworkManagerProxy::new(bus)).ok());
        } else if !nm_available {
            self.proxy = None;
        }
        let mut prev_nets = std::mem::take(&mut self.connection_wrappers);
        let mut connections = HashMap::new();
        for if_name in InterfaceIter::new() {
            if if_name.starts_with("lo") {
                continue;
            }
            let wrapper = if nm_available {
                self.proxy.as_ref().zip(bus).and_then(|(proxy, bus)| {
                    prev_nets.remove(&*if_name).or_else(|| {
                        NetworkWrapper::new(rt, proxy, bus, &if_name, &mut self.device_name_cache)
                    })
                })
            } else {
                None
            };
            let mut connection = if let (Some(mut wrapper), Some(bus)) = (wrapper, bus) {
                wrapper.refresh(rt, bus);
                let connection = wrapper.connection.clone();
                self.connection_wrappers
                    .insert(if_name.to_string(), wrapper);
                connection
            } else {
                // Keep Wi-Fi available on systems without NetworkManager. The
                // sampler still checks the MAC and connected state on every read.
                let root = std::path::Path::new("/sys/class/net").join(&*if_name);
                if !root.join("phy80211").exists() {
                    continue;
                }
                let Ok(mac) = std::fs::read_to_string(root.join("address")) else {
                    continue;
                };
                Connection {
                    id: if_name.to_string(),
                    hw_address: mac.trim().to_owned(),
                    kind: ConnectionKind::Wireless as i32,
                    state: magpie_platform::network::ConnectionState::Unknown as i32,
                    ..Default::default()
                }
            };
            if connection.kind() == ConnectionKind::Wireless {
                wireless::refresh_link(&mut connection);
            }
            connections.insert(if_name.into_owned(), connection);
        }
        self.connections = connections;
    }

    fn cached_entries(&self) -> &HashMap<String, Connection> {
        &self.connections
    }
}
